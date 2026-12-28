use prost::Message;
use router_protocol::transition::{
    BranchRetention, BranchRule, CheckpointData, ControllerCommand, ControllerCommandKind,
    ControllerEvent, ControllerState, MigrationProposal, RestoreOffer, StatusCode, checkpoint_data,
};

#[test]
fn explicit_retention_is_additive_and_presence_safe() {
    let inherited = BranchRule {
        readable: None,
        writable: None,
        archive_on_disconnect: None,
        restore_on_reconnect: None,
        retention: BranchRetention::Unspecified as i32,
    };
    let explicit = BranchRule {
        retention: BranchRetention::BranchArchive as i32,
        ..inherited.clone()
    };
    assert_eq!(inherited.retention, 0);
    assert_eq!(explicit.retention, BranchRetention::BranchArchive as i32);
    assert_eq!(BranchRetention::BranchDelete as i32, 3);
    assert_eq!(
        BranchRule::decode(inherited.encode_to_vec().as_slice()).unwrap(),
        inherited
    );
    assert_eq!(
        BranchRule::decode(explicit.encode_to_vec().as_slice()).unwrap(),
        explicit
    );
}

#[test]
fn restore_checkpoint_carries_version_and_distinguishes_empty_from_absent() {
    let empty = RestoreOffer {
        checkpoint_id: "cp-1".into(),
        connection_generation: 4,
        checkpoint_json: Vec::new(),
        checkpoint: Some(CheckpointData {
            value: Some(checkpoint_data::Value::CheckpointJson(Vec::new())),
            format_version: "format-2".into(),
        }),
    };
    let absent = RestoreOffer {
        checkpoint_id: "cp-2".into(),
        connection_generation: 4,
        checkpoint_json: Vec::new(),
        checkpoint: None,
    };
    let decoded = RestoreOffer::decode(empty.encode_to_vec().as_slice()).unwrap();
    assert_eq!(
        decoded.checkpoint.as_ref().unwrap().format_version,
        "format-2"
    );
    assert!(matches!(
        decoded.checkpoint.unwrap_or_default().value,
        Some(checkpoint_data::Value::CheckpointJson(ref bytes)) if bytes.is_empty()
    ));
    assert!(
        RestoreOffer::decode(absent.encode_to_vec().as_slice())
            .unwrap()
            .checkpoint
            .is_none()
    );
}

#[test]
fn migration_checkpoint_version_round_trips_with_proposal_identity() {
    let proposal = MigrationProposal {
        proposal_id: "proposal-9".into(),
        module_id: "module-a".into(),
        current_values: vec![],
        proposed_values: vec![],
        proposed_versions: None,
        proposed_checkpoint: vec![],
        checkpoint: Some(CheckpointData {
            value: Some(checkpoint_data::Value::NoCheckpoint(true)),
            format_version: "format-3".into(),
        }),
        proposed_ownership: None,
        module_generation: 0,
        controller_generation: 0,
    };
    let decoded = MigrationProposal::decode(proposal.encode_to_vec().as_slice()).unwrap();
    assert_eq!(decoded.proposal_id, "proposal-9");
    let checkpoint = decoded.checkpoint.unwrap();
    assert_eq!(checkpoint.format_version, "format-3");
    assert_eq!(
        checkpoint.value,
        Some(checkpoint_data::Value::NoCheckpoint(true))
    );
}

#[test]
fn stop_and_resume_use_existing_correlated_controller_wire() {
    let stop = ControllerCommand {
        kind: ControllerCommandKind::Stop as i32,
        ..Default::default()
    };
    let resume = ControllerCommand {
        kind: ControllerCommandKind::Resume as i32,
        ..Default::default()
    };
    assert_eq!(
        ControllerCommand::decode(stop.encode_to_vec().as_slice()).unwrap(),
        stop
    );
    assert_eq!(
        ControllerCommand::decode(resume.encode_to_vec().as_slice()).unwrap(),
        resume
    );
    let stopped = ControllerEvent {
        status: StatusCode::Ok as i32,
        controller_state: ControllerState::ControllerStopped as i32,
        detail: "stopped".into(),
        ..Default::default()
    };
    assert_eq!(
        ControllerEvent::decode(stopped.encode_to_vec().as_slice()).unwrap(),
        stopped
    );
}
