use serde::{Deserialize, Serialize};

use crate::error::{ErrorCode, HarnessError};
use crate::policy::Risk;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Prepared,
    Running,
    AwaitingApproval,
    Paused,
    Interrupted,
    Failed,
    Cancelled,
    Succeeded,
}

impl RunStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled | Self::Succeeded)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StepStatus {
    Pending,
    Running,
    AwaitingApproval,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Command {
    Start,
    Pause,
    Resume,
    Approve {
        #[serde(rename = "checkpointId")]
        checkpoint_id: String,
    },
    Reject {
        #[serde(rename = "checkpointId")]
        checkpoint_id: String,
        #[serde(default)]
        reason: Option<String>,
    },
    Cancel {
        #[serde(default)]
        reason: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PendingControl {
    Pause,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    pub id: String,
    pub step_id: String,
    pub revision: u64,
    pub plan_version: u64,
    pub tool_version: u32,
    pub risk: Risk,
    pub digest: String,
    pub summary: String,
    pub consumed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunState {
    pub run_id: String,
    pub owner: String,
    pub revision: u64,
    pub plan_version: u64,
    pub status: RunStatus,
    pub active_step_id: Option<String>,
    pub pending_checkpoint: Option<Checkpoint>,
    pub pending_control: Option<PendingControl>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    DispatchNextStep,
    ConsumeCheckpointAndExecute { checkpoint_id: String },
    RecordPendingControl(PendingControl),
    EmitTerminal,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transition {
    pub next_state: RunState,
    pub action: Action,
}

pub fn transition(state: &RunState, command: Command) -> Result<Transition, HarnessError> {
    if state.status.is_terminal() {
        return Err(HarnessError::new(
            ErrorCode::InvalidTransition,
            format!(
                "Run '{}' is already in terminal state {:?}",
                state.run_id, state.status
            ),
        ));
    }

    let mut next = state.clone();
    next.revision += 1;

    match (state.status, command) {
        (RunStatus::Prepared, Command::Start) => {
            next.status = RunStatus::Running;
            Ok(Transition {
                next_state: next,
                action: Action::DispatchNextStep,
            })
        }
        (RunStatus::Prepared, Command::Cancel { .. })
        | (RunStatus::Paused, Command::Cancel { .. })
        | (RunStatus::AwaitingApproval, Command::Cancel { .. })
        | (RunStatus::Interrupted, Command::Cancel { .. }) => {
            next.status = RunStatus::Cancelled;
            next.pending_checkpoint = None;
            next.pending_control = None;
            Ok(Transition {
                next_state: next,
                action: Action::EmitTerminal,
            })
        }
        (RunStatus::Running, Command::Pause) => {
            // Cancel always takes priority over pause.
            let ctrl = if next.pending_control == Some(PendingControl::Cancel) {
                PendingControl::Cancel
            } else {
                PendingControl::Pause
            };
            next.pending_control = Some(ctrl);
            Ok(Transition {
                next_state: next,
                action: Action::RecordPendingControl(ctrl),
            })
        }
        (RunStatus::Running, Command::Cancel { .. }) => {
            next.pending_control = Some(PendingControl::Cancel);
            Ok(Transition {
                next_state: next,
                action: Action::RecordPendingControl(PendingControl::Cancel),
            })
        }
        (RunStatus::Paused, Command::Resume) => {
            next.status = RunStatus::Running;
            next.pending_control = None;
            Ok(Transition {
                next_state: next,
                action: Action::DispatchNextStep,
            })
        }
        (RunStatus::AwaitingApproval, Command::Approve { checkpoint_id }) => {
            let cp = state.pending_checkpoint.as_ref().ok_or_else(|| {
                HarnessError::new(
                    ErrorCode::CheckpointStale,
                    "No active checkpoint awaiting approval",
                )
            })?;
            if cp.consumed || cp.id != checkpoint_id || cp.plan_version != state.plan_version {
                return Err(HarnessError::new(
                    ErrorCode::CheckpointStale,
                    format!("Checkpoint '{}' is stale or already consumed", checkpoint_id),
                ));
            }
            let mut consumed_cp = cp.clone();
            consumed_cp.consumed = true;
            next.pending_checkpoint = Some(consumed_cp);
            next.status = RunStatus::Running;
            Ok(Transition {
                next_state: next,
                action: Action::ConsumeCheckpointAndExecute { checkpoint_id },
            })
        }
        (RunStatus::AwaitingApproval, Command::Reject { checkpoint_id, .. }) => {
            let cp = state.pending_checkpoint.as_ref().ok_or_else(|| {
                HarnessError::new(
                    ErrorCode::CheckpointStale,
                    "No active checkpoint awaiting approval",
                )
            })?;
            if cp.consumed || cp.id != checkpoint_id {
                return Err(HarnessError::new(
                    ErrorCode::CheckpointStale,
                    format!("Checkpoint '{}' is stale or already consumed", checkpoint_id),
                ));
            }
            next.pending_checkpoint = None;
            next.status = RunStatus::Cancelled;
            Ok(Transition {
                next_state: next,
                action: Action::EmitTerminal,
            })
        }
        (RunStatus::Interrupted, Command::Resume) => {
            // Interrupted runs with unknown external effects require explicit inspection;
            // caller/runtime verifies idempotency before allowing resume.
            next.status = RunStatus::Running;
            next.pending_control = None;
            Ok(Transition {
                next_state: next,
                action: Action::DispatchNextStep,
            })
        }
        (status, cmd) => Err(HarnessError::new(
            ErrorCode::InvalidTransition,
            format!("Command {:?} is not allowed in state {:?}", cmd, status),
        )),
    }
}
