//! Pure-Rust native egui panel & event merger for Spatial Harness V2 (T07).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use harness_core::{
    Command, CommandEnvelope, HarnessEvent, Limits, Permission, RunStatus, ScopeView, TaskMode,
    PROTOCOL_VERSION_V2,
};
use harness_runtime::tools::register_all_tools;
use harness_runtime::{Grant, HarnessService, RunSnapshot, ToolRegistry};

const NATIVE_OWNER: &str = "app-native";
const NATIVE_SCOPE: &str = "native-scope";

#[derive(Debug, Clone, Default)]
pub struct HarnessV2PanelState {
    pub mode: Option<TaskMode>,
    pub active_run: Option<RunSnapshot>,
    pub events: Vec<HarnessEvent>,
    pub last_seq: u64,
    pub needs_resync: bool,
    pub status_message: Option<String>,
    pub command_seq: u64,
}

impl HarnessV2PanelState {
    pub fn apply_snapshot(&mut self, snap: RunSnapshot) {
        if let Some(cur) = &self.active_run {
            if cur.run_id == snap.run_id && snap.revision < cur.revision {
                return;
            }
        }
        let same_run = self
            .active_run
            .as_ref()
            .map(|r| r.run_id == snap.run_id)
            .unwrap_or(false);
        self.last_seq = if same_run {
            self.last_seq.max(snap.last_seq)
        } else {
            self.events.clear();
            snap.last_seq
        };
        self.active_run = Some(snap);
        self.needs_resync = false;
    }

    /// Merges incoming events with deduplication, stale-run filtering, and sequence-gap detection.
    pub fn merge_events(&mut self, run_id: &str, incoming: &[HarnessEvent]) {
        let Some(active) = &mut self.active_run else {
            return;
        };
        if active.run_id != run_id || incoming.is_empty() {
            return;
        }
        let mut sorted = incoming.to_vec();
        sorted.sort_by_key(|e| e.seq);

        let mut seen: BTreeSet<u64> = self.events.iter().map(|e| e.seq).collect();
        for ev in sorted {
            if ev.run_id != active.run_id {
                continue;
            }
            if seen.contains(&ev.seq) || ev.seq <= self.last_seq {
                continue;
            }
            if self.last_seq > 0 && ev.seq > self.last_seq + 1 {
                self.needs_resync = true;
            }
            seen.insert(ev.seq);
            self.last_seq = self.last_seq.max(ev.seq);
            if ev.revision > active.revision {
                active.revision = ev.revision;
            }
            active.last_seq = self.last_seq;
            self.events.push(ev);
        }
    }
}

pub struct NativeHarnessHost {
    service: Arc<HarnessService>,
    allowed_roots: Mutex<Vec<PathBuf>>,
}

impl NativeHarnessHost {
    pub fn open(data_root: &Path) -> Result<Self, String> {
        let mut reg = ToolRegistry::new();
        register_all_tools(&mut reg).map_err(|e| e.to_string())?;
        let service = HarnessService::open(data_root, reg, Limits::default())
            .map_err(|e| e.to_string())?;
        Ok(Self {
            service: Arc::new(service),
            allowed_roots: Mutex::new(Vec::new()),
        })
    }

    pub fn service(&self) -> &Arc<HarnessService> {
        &self.service
    }

    pub fn scope(&self) -> ScopeView {
        let mut scope = ScopeView::empty(NATIVE_OWNER, NATIVE_SCOPE, TaskMode::Hybrid);
        scope.permissions.insert(Permission::WorkspaceRead);
        scope.permissions.insert(Permission::WorkspaceStage);
        scope
    }

    pub fn grant(&self) -> Grant {
        Grant {
            owner: NATIVE_OWNER.to_string(),
            scope_id: NATIVE_SCOPE.to_string(),
            grant_version: 1,
            allowed_roots: self.allowed_roots.lock().unwrap().clone(),
            revoked: false,
        }
    }

    pub fn allow_root(&self, root: PathBuf) {
        let mut roots = self.allowed_roots.lock().unwrap();
        if !roots.contains(&root) {
            roots.push(root);
        }
    }

    pub fn cancel_run(&self, run_id: &str, expected_revision: u64, command_id: String) -> Result<RunStatus, String> {
        let receipt = self
            .service
            .dispatch(
                NATIVE_OWNER,
                CommandEnvelope {
                    protocol_version: PROTOCOL_VERSION_V2,
                    run_id: run_id.to_string(),
                    expected_revision,
                    command_id,
                    command: Command::Cancel {
                        reason: Some("Cancelled from Task Center".into()),
                    },
                },
            )
            .map_err(|e| e.to_string())?;
        Ok(receipt.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use harness_core::EventType;
    use serde_json::json;

    fn sample_snapshot(rev: u64, seq: u64) -> RunSnapshot {
        RunSnapshot {
            protocol_version: PROTOCOL_VERSION_V2,
            run_id: "run-1".into(),
            owner: NATIVE_OWNER.into(),
            revision: rev,
            plan_version: 1,
            mode: TaskMode::General,
            status: RunStatus::Running,
            last_seq: seq,
            active_step_id: None,
            pending_checkpoint: None,
            pending_control: None,
            steps: vec![],
            resources: vec![],
            error: None,
        }
    }

    #[test]
    fn native_harness_event_merger_handles_duplicates_gaps_and_stale_runs() {
        let mut state = HarnessV2PanelState::default();
        state.apply_snapshot(sample_snapshot(2, 2));

        let events = vec![
            HarnessEvent {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: "run-other".into(),
                revision: 10,
                seq: 3,
                event_type: EventType::RunStateChanged,
                step_id: None,
                payload: json!({}),
            },
            HarnessEvent {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: "run-1".into(),
                revision: 2,
                seq: 2,
                event_type: EventType::StepStarted,
                step_id: None,
                payload: json!({}),
            },
            HarnessEvent {
                protocol_version: PROTOCOL_VERSION_V2,
                run_id: "run-1".into(),
                revision: 4,
                seq: 4,
                event_type: EventType::ArtifactCommitted,
                step_id: None,
                payload: json!({}),
            },
        ];

        state.merge_events("run-1", &events);
        assert_eq!(state.events.len(), 1);
        assert_eq!(state.last_seq, 4);
        assert!(state.needs_resync, "gap between seq 2 and seq 4 must flag resync");

        state.apply_snapshot(sample_snapshot(5, 4));
        assert!(!state.needs_resync);
    }
}
