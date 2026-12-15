#![forbid(unsafe_code)]

pub mod v1 {
    tonic::include_proto!("router.module.v1");
}

pub mod link {
    tonic::include_proto!("yami.router.v1");
}

pub mod link_next {
    tonic::include_proto!("yami.router.v2");
}

#[cfg(test)]
mod tests {
    use prost::Message;
    use prost_types::FileDescriptorSet;

    use super::v1::{
        ClientFrame, Handshake, Id, OutcomeKind, ProtocolVersion, ServerFrame, Terminal,
        TerminalOutcome, client_frame, server_frame,
    };

    #[test]
    fn generated_service_and_messages_are_available() {
        let mut frame = ClientFrame {
            protocol: Some(ProtocolVersion { major: 1, minor: 2 }),
            connection_generation: Some(Id {
                value: "generation-1".to_owned(),
            }),
            message_id: Some(Id {
                value: "message-1".to_owned(),
            }),
            body: Some(client_frame::Body::Handshake(Handshake {
                supported_protocol: None,
                configured_module_id: "module-a".to_owned(),
                router_instance_id: None,
                connection_nonce: None,
                extensions: Vec::new(),
            })),
        };

        let encoded = frame.encode_to_vec();
        frame.body = None;
        let decoded = ClientFrame::decode(encoded.as_slice()).unwrap();
        assert!(matches!(
            decoded.body,
            Some(client_frame::Body::Handshake(_))
        ));

        let _server_frame = ServerFrame {
            protocol: None,
            connection_generation: None,
            message_id: None,
            body: Some(server_frame::Body::Terminal(Terminal {
                invocation_id: None,
                outcome: Some(TerminalOutcome {
                    outcome: OutcomeKind::Unknown as i32,
                    cause: 13,
                    execution: 2,
                    result: None,
                    safe_message: String::new(),
                    diagnostic_id: String::new(),
                    retry_hint: false,
                    target_code_namespace: String::new(),
                    target_code: String::new(),
                }),
            })),
        };

        let service_name =
            <super::v1::module_link_server::ModuleLinkServer<()>
                as tonic::server::NamedService>::NAME;
        assert_eq!(service_name, "router.module.v1.ModuleLink");
    }

    #[test]
    fn descriptor_matches_control_envelope_and_terminal_wire_contract() {
        let descriptor = FileDescriptorSet::decode(
            include_bytes!(concat!(env!("OUT_DIR"), "/file_descriptor_set.bin")).as_ref(),
        )
        .unwrap();
        let file = descriptor
            .file
            .iter()
            .find(|file| file.name.as_deref() == Some("router_module.proto"))
            .expect("compiled router_module.proto descriptor");

        for (message_name, expected_fields) in [
            (
                "ClientFrame",
                &[
                    ("protocol", 1),
                    ("connection_generation", 2),
                    ("message_id", 3),
                    ("transfer_grant", 20),
                ][..],
            ),
            (
                "TransferGrant",
                &[
                    ("transfer_id", 1),
                    ("runtime_id", 2),
                    ("invocation_id", 3),
                    ("max_bytes", 4),
                    ("remaining_ttl_ms", 5),
                ][..],
            ),
            (
                "ServerFrame",
                &[
                    ("protocol", 1),
                    ("connection_generation", 2),
                    ("message_id", 3),
                    ("operation_item", 30),
                    ("route_cancel", 31),
                ][..],
            ),
            ("OperationDescriptor", &[("item_schema", 10)][..]),
            ("RouteCancel", &[("request_id", 1)][..]),
            (
                "OperationItem",
                &[("invocation_id", 1), ("sequence", 2), ("payload", 3)][..],
            ),
            (
                "TerminalOutcome",
                &[
                    ("outcome", 1),
                    ("cause", 2),
                    ("execution", 3),
                    ("result", 4),
                    ("safe_message", 5),
                    ("diagnostic_id", 6),
                    ("retry_hint", 7),
                    ("target_code_namespace", 8),
                    ("target_code", 9),
                ][..],
            ),
            (
                "JsonPayload",
                &[
                    ("utf8_json", 1),
                    ("schema_id", 2),
                    ("schema_profile", 3),
                    ("schema_digest", 4),
                ][..],
            ),
        ] {
            let message = file
                .message_type
                .iter()
                .find(|message| message.name.as_deref() == Some(message_name))
                .unwrap_or_else(|| panic!("missing message {message_name}"));
            let actual: Vec<_> = message
                .field
                .iter()
                .map(|field| (field.name.as_deref().unwrap(), field.number.unwrap()))
                .collect();
            for expected in expected_fields {
                assert!(
                    actual.contains(expected),
                    "field mapping for {message_name} is missing {expected:?}"
                );
            }
        }

        for (enum_name, expected_values) in [
            (
                "OutcomeKind",
                &[
                    ("OUTCOME_UNSPECIFIED", 0),
                    ("SUCCEEDED", 1),
                    ("FAILED", 2),
                    ("CANCELLED", 3),
                    ("UNKNOWN", 4),
                ][..],
            ),
            (
                "ExecutionKnowledge",
                &[
                    ("EXECUTION_KNOWLEDGE_UNSPECIFIED", 0),
                    ("NOT_STARTED", 1),
                    ("POSSIBLY_STARTED", 2),
                    ("COMPLETED", 3),
                    ("NOT_APPLICABLE", 4),
                ][..],
            ),
        ] {
            let value = file
                .enum_type
                .iter()
                .find(|value| value.name.as_deref() == Some(enum_name))
                .unwrap_or_else(|| panic!("missing enum {enum_name}"));
            let actual: Vec<_> = value
                .value
                .iter()
                .map(|entry| (entry.name.as_deref().unwrap(), entry.number.unwrap()))
                .collect();
            assert_eq!(actual, expected_values, "numeric mapping for {enum_name}");
        }
    }

    #[test]
    fn descriptor_preserves_reserved_tags_and_field_numbers() {
        let descriptor = FileDescriptorSet::decode(
            include_bytes!(concat!(env!("OUT_DIR"), "/file_descriptor_set.bin")).as_ref(),
        )
        .unwrap();
        let file = descriptor
            .file
            .iter()
            .find(|file| file.name.as_deref() == Some("router_module.proto"))
            .expect("compiled router_module.proto descriptor");

        let client_frame = file
            .message_type
            .iter()
            .find(|message| message.name.as_deref() == Some("ClientFrame"))
            .unwrap();
        assert!(
            client_frame
                .reserved_range
                .iter()
                .any(|range| range.start == Some(19) && range.end == Some(20))
        );
        assert!(
            client_frame
                .field
                .iter()
                .any(|field| field.name.as_deref() == Some("branch_group_result")
                    && field.number == Some(18))
        );

        let server_frame = file
            .message_type
            .iter()
            .find(|message| message.name.as_deref() == Some("ServerFrame"))
            .unwrap();
        assert!(
            server_frame
                .reserved_range
                .iter()
                .any(|range| range.start == Some(25) && range.end == Some(30))
        );
        assert!(server_frame.field.iter().any(|field| field.name.as_deref()
            == Some("branch_group_request")
            && field.number == Some(24)));

        let outcome_kind = file
            .enum_type
            .iter()
            .find(|value| value.name.as_deref() == Some("OutcomeKind"))
            .unwrap();
        assert!(
            outcome_kind.value.iter().any(|value| {
                value.name.as_deref() == Some("UNKNOWN") && value.number == Some(4)
            })
        );
    }
}
