use harness_core::{
    transition, Action, Checkpoint, Command, ErrorCode, PendingControl, Risk, RunState, RunStatus,
};

fn base_state(status: RunStatus) -> RunState {
    RunState {
        run_id: "run-1".into(),
        owner: "user-1".into(),
        revision: 1,
        plan_version: 1,
        status,
        active_step_id: None,
        pending_checkpoint: None,
        pending_control: None,
    }
}

#[test]
fn valid_lifecycle_transitions_increment_revision() {
    let s0 = base_state(RunStatus::Prepared);
    let t1 = transition(&s0, Command::Start).unwrap();
    assert_eq!(t1.next_state.status, RunStatus::Running);
    assert_eq!(t1.next_state.revision, 2);
    assert_eq!(t1.action, Action::DispatchNextStep);

    let t2 = transition(&t1.next_state, Command::Pause).unwrap();
    assert_eq!(t2.next_state.pending_control, Some(PendingControl::Pause));

    // Cancel takes priority over pending pause
    let t3 = transition(&t2.next_state, Command::Cancel { reason: Some("stop".into()) }).unwrap();
    assert_eq!(t3.next_state.pending_control, Some(PendingControl::Cancel));
}

#[test]
fn checkpoint_approve_and_reject_validate_id_and_single_consumption() {
    let mut s = base_state(RunStatus::AwaitingApproval);
    s.pending_checkpoint = Some(Checkpoint {
        id: "cp-1".into(),
        step_id: "read".into(),
        revision: 1,
        plan_version: 1,
        tool_version: 1,
        risk: Risk::L2,
        digest: "abc123".into(),
        summary: "Read stations.csv".into(),
        consumed: false,
    });

    // Wrong checkpoint id rejected
    let err = transition(
        &s,
        Command::Approve {
            checkpoint_id: "cp-wrong".into(),
        },
    )
    .unwrap_err();
    assert_eq!(err.code, ErrorCode::CheckpointStale);

    // Valid approve consumes checkpoint
    let t = transition(
        &s,
        Command::Approve {
            checkpoint_id: "cp-1".into(),
        },
    )
    .unwrap();
    assert_eq!(t.next_state.status, RunStatus::Running);
    assert!(t.next_state.pending_checkpoint.as_ref().unwrap().consumed);

    // Reject transitions to Cancelled
    let rej = transition(
        &s,
        Command::Reject {
            checkpoint_id: "cp-1".into(),
            reason: Some("no".into()),
        },
    )
    .unwrap();
    assert_eq!(rej.next_state.status, RunStatus::Cancelled);
    assert!(rej.next_state.pending_checkpoint.is_none());
}

#[test]
fn terminal_states_reject_further_commands() {
    for terminal in [RunStatus::Succeeded, RunStatus::Failed, RunStatus::Cancelled] {
        let s = base_state(terminal);
        let err = transition(&s, Command::Start).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidTransition);
    }
}
