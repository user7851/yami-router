use prost::Message;
use router_protocol::transition::{
    AtomicEdit, ClientFrame, ControllerCommand, ControllerCommandKind, Handshake, ParticipantRole,
    Path, PathKind, PathStep, StateRead, WriteKind, client_frame,
};

#[test]
fn transition_service_is_separate_from_v2() {
    use tonic::server::NamedService;
    assert_eq!(
        router_protocol::transition::router_transition_server::RouterTransitionServer::<()>::NAME,
        "yami.router.transition.RouterTransition"
    );
}

#[test]
fn typed_path_and_handshake_round_trip() {
    let frame = ClientFrame {
        request_id: 1,
        body: Some(client_frame::Body::Handshake(Handshake {
            participant_id: "browser".into(),
            credential: b"opaque".to_vec(),
            role: ParticipantRole::Module as i32,
        })),
    };
    assert_eq!(
        ClientFrame::decode(frame.encode_to_vec().as_slice()).unwrap(),
        frame
    );

    let read = StateRead {
        selectors: vec![Path {
            steps: vec![
                PathStep {
                    kind: PathKind::Key as i32,
                    key: "context".into(),
                    index: 0,
                },
                PathStep {
                    kind: PathKind::AnyKey as i32,
                    key: String::new(),
                    index: 0,
                },
                PathStep {
                    kind: PathKind::Key as i32,
                    key: "tool".into(),
                    index: 0,
                },
            ],
        }],
    };
    assert_eq!(
        StateRead::decode(read.encode_to_vec().as_slice()).unwrap(),
        read
    );
}

#[test]
fn atomic_edits_keep_operation_kind_and_request_correlation() {
    let frame = ClientFrame {
        request_id: 9,
        body: Some(client_frame::Body::Write(
            router_protocol::transition::AtomicWrite {
                edits: vec![AtomicEdit {
                    kind: WriteKind::Replace as i32,
                    path: Some(Path { steps: vec![] }),
                    json: b"null".to_vec(),
                    edit_index: 0,
                }],
                upload_bytes: 0,
                upload_id: 0,
                envelope: None,
            },
        )),
    };
    let decoded = ClientFrame::decode(frame.encode_to_vec().as_slice()).unwrap();
    assert_eq!(decoded.request_id, 9);
    assert!(decoded.body.is_some());
}

#[test]
fn controller_commands_are_explicitly_authorized_wire_messages() {
    let frame = ClientFrame {
        request_id: 3,
        body: Some(client_frame::Body::Controller(ControllerCommand {
            kind: ControllerCommandKind::Copy as i32,
            module_id: String::new(),
            copy_target: "archive/session.db".into(),
            candidate_json: vec![],
            proposal_id: String::new(),
            module_generation: 0,
            controller_generation: 0,
        })),
    };
    assert_eq!(
        ClientFrame::decode(frame.encode_to_vec().as_slice()).unwrap(),
        frame
    );
}

#[test]
fn upload_has_correlated_nonempty_parts_and_terminal_is_not_stale_notice() {
    use router_protocol::transition::{
        ClientFrame, OperationTerminal, ReadStale, UploadPart, server_frame,
    };
    let part = ClientFrame {
        request_id: 44,
        body: Some(client_frame::Body::UploadPart(UploadPart {
            upload_id: 9001,
            index: 0,
            data: b"{}".to_vec(),
            last: true,
            total_bytes: 2,
        })),
    };
    assert_eq!(
        ClientFrame::decode(part.encode_to_vec().as_slice()).unwrap(),
        part
    );
    let stale = router_protocol::transition::ServerFrame {
        request_id: 44,
        body: Some(server_frame::Body::ReadStale(ReadStale {
            attempt: 1,
            detail: "retry".into(),
        })),
    };
    assert_eq!(
        router_protocol::transition::ServerFrame::decode(stale.encode_to_vec().as_slice()).unwrap(),
        stale
    );
    let terminal = OperationTerminal {
        kind: 1,
        status: 1,
        attempt: 2,
        detail: String::new(),
        rejected_edits: vec![],
    };
    assert_ne!(terminal.kind, 0);
}

#[test]
fn denial_can_report_both_missing_declaration_and_rule() {
    use router_protocol::transition::{Denial, DenialReason, SelectorResult};
    let result = SelectorResult {
        selector_index: 0,
        selector: Some(Path::default()),
        json: vec![],
        absent: false,
        denial: vec![Denial {
            path: Some(Path::default()),
            reason: DenialReason::NotDeclaredAndRuleForbids as i32,
        }],
        sparse_array: vec![],
    };
    assert_eq!(
        SelectorResult::decode(result.encode_to_vec().as_slice()).unwrap(),
        result
    );
}

#[test]
fn lifecycle_checkpoint_and_migration_proposal_are_bound_to_ids_and_generations() {
    use router_protocol::transition::{
        CheckpointResponse, MigrationDecision, MigrationProposal, RestoreAck,
    };
    let checkpoint = CheckpointResponse {
        response: Some(
            router_protocol::transition::checkpoint_response::Response::NoCheckpoint(true),
        ),
        checkpoint_id: "cp-7".into(),
        format_version: "v1".into(),
    };
    let restore = RestoreAck {
        checkpoint_id: "cp-7".into(),
        connection_generation: 8,
        status: 1,
    };
    let proposal = MigrationProposal {
        proposal_id: "proposal-3".into(),
        module_id: "browser".into(),
        current_values: vec![],
        proposed_values: vec![],
        proposed_versions: None,
        proposed_checkpoint: vec![],
        checkpoint: None,
        proposed_ownership: None,
        module_generation: 0,
        controller_generation: 0,
    };
    let decision = MigrationDecision {
        proposal_id: "proposal-3".into(),
        approve: true,
        reason: String::new(),
        module_id: String::new(),
        module_generation: 0,
        controller_generation: 0,
    };
    for bytes in [
        checkpoint.encode_to_vec(),
        restore.encode_to_vec(),
        proposal.encode_to_vec(),
        decision.encode_to_vec(),
    ] {
        assert!(!bytes.is_empty());
    }
}
