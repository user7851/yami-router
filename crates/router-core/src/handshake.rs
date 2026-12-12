use crate::{
    AcceptedDescriptor, DescriptorPolicy, DescriptorValidationError, GenerationId,
    ModuleDescriptor, ProtocolVersion, ProtocolVersionRange,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HandshakeAck {
    pub selected_protocol: ProtocolVersion,
    pub descriptor: ModuleDescriptor,
    pub generation_id: GenerationId,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedHandshake {
    selected_protocol: ProtocolVersion,
    descriptor: AcceptedDescriptor,
    generation_id: GenerationId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandshakeValidationError {
    UnsupportedProtocolVersion,
    Descriptor(DescriptorValidationError),
}

impl std::fmt::Display for HandshakeValidationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedProtocolVersion => {
                formatter.write_str("selected protocol version is outside the configured range")
            }
            Self::Descriptor(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for HandshakeValidationError {}

impl From<DescriptorValidationError> for HandshakeValidationError {
    fn from(error: DescriptorValidationError) -> Self {
        Self::Descriptor(error)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadyError {
    MissingGeneration,
    InvalidGeneration,
    WrongGeneration,
}

impl std::fmt::Display for ReadyError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingGeneration => formatter.write_str("Ready lacks a generation ID"),
            Self::InvalidGeneration => formatter.write_str("Ready has an invalid generation ID"),
            Self::WrongGeneration => formatter.write_str("Ready references a different generation"),
        }
    }
}

impl std::error::Error for ReadyError {}

impl ValidatedHandshake {
    pub fn selected_protocol(&self) -> ProtocolVersion {
        self.selected_protocol
    }

    pub fn descriptor(&self) -> &AcceptedDescriptor {
        &self.descriptor
    }

    pub fn generation_id(&self) -> &GenerationId {
        &self.generation_id
    }

    pub fn accept_ready(&self, generation_id: &GenerationId) -> Result<(), ReadyError> {
        if generation_id != &self.generation_id {
            return Err(ReadyError::WrongGeneration);
        }
        Ok(())
    }
}

pub fn validate_handshake(
    supported_protocols: ProtocolVersionRange,
    descriptor_policy: &DescriptorPolicy,
    ack: HandshakeAck,
) -> Result<ValidatedHandshake, HandshakeValidationError> {
    supported_protocols
        .validate()
        .map_err(|_| HandshakeValidationError::UnsupportedProtocolVersion)?;
    if ack.selected_protocol.major != supported_protocols.major
        || ack.selected_protocol.minor < supported_protocols.min_minor
        || ack.selected_protocol.minor > supported_protocols.max_minor
    {
        return Err(HandshakeValidationError::UnsupportedProtocolVersion);
    }

    let descriptor = descriptor_policy.validate(&ack.descriptor)?;
    Ok(ValidatedHandshake {
        selected_protocol: ack.selected_protocol,
        descriptor,
        generation_id: ack.generation_id,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::{HandshakeAck, HandshakeValidationError, ReadyError, validate_handshake};
    use crate::{
        DescriptorPolicy, ExtensionVersion, GenerationId, ModuleDescriptor, ProtocolVersion,
        ProtocolVersionRange,
    };

    fn policy() -> DescriptorPolicy {
        DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: ["tools".to_owned()].into_iter().collect(),
            required_capabilities: ["tools".to_owned()].into_iter().collect(),
            supported_extensions: BTreeMap::new(),
            required_extensions: BTreeMap::new(),
        }
    }

    fn ack() -> HandshakeAck {
        HandshakeAck {
            selected_protocol: ProtocolVersion { major: 1, minor: 2 },
            descriptor: ModuleDescriptor {
                module_id: "module-a".to_owned(),
                capabilities: vec!["tools".to_owned()],
                extensions: vec![ExtensionVersion {
                    id: "unknown-optional".to_owned(),
                    major: 9,
                    minor: 1,
                    required: false,
                }],
            },
            generation_id: GenerationId::new("generation-17").unwrap(),
        }
    }

    fn range() -> ProtocolVersionRange {
        ProtocolVersionRange {
            major: 1,
            min_minor: 0,
            max_minor: 4,
        }
    }

    #[test]
    fn validated_handshake_pins_snapshot_and_ready_must_match_generation() {
        let validated = validate_handshake(range(), &policy(), ack()).unwrap();
        assert_eq!(
            validated.selected_protocol(),
            ProtocolVersion { major: 1, minor: 2 }
        );
        assert_eq!(validated.descriptor().module_id(), "module-a");
        assert_eq!(validated.generation_id().as_str(), "generation-17");
        assert_eq!(
            validated.accept_ready(&GenerationId::new("generation-17").unwrap()),
            Ok(())
        );
        assert_eq!(
            validated.accept_ready(&GenerationId::new("generation-18").unwrap()),
            Err(ReadyError::WrongGeneration)
        );
    }

    #[test]
    fn rejects_selected_version_outside_offer_before_descriptor_acceptance() {
        let mut bad_ack = ack();
        bad_ack.selected_protocol.minor = 8;
        assert_eq!(
            validate_handshake(range(), &policy(), bad_ack),
            Err(HandshakeValidationError::UnsupportedProtocolVersion)
        );
    }

    #[test]
    fn validated_snapshot_is_immutable_value() {
        let validated = validate_handshake(range(), &policy(), ack()).unwrap();
        let original = validated.clone();
        assert_eq!(validated, original);
        assert_eq!(
            validated.descriptor().capabilities(),
            &BTreeSet::from(["tools".to_owned()])
        );
    }
}
