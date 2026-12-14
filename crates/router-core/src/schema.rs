use std::collections::BTreeMap;
use std::fmt;

use router_json_schema::{CompiledSchema, ErrorClass, Limits, PROFILE_ID, ValidationError};
use router_protocol::v1 as wire;

use crate::{
    GenerationId, InvocationLifecycle, JsonPayload, PayloadDigest, ReadyError, ValidatedHandshake,
};

pub const OPERATION_ITEMS_PROFILE_ID: &str = "operation-items";
pub const OPERATION_ITEMS_PROFILE_VERSION: (u32, u32) = (1, 0);
pub const ROUTE_CANCEL_PROFILE_ID: &str = "route-cancel";
pub const ROUTE_CANCEL_PROFILE_VERSION: (u32, u32) = (1, 0);
pub const ORDERED_SOURCE_PROFILE_ID: &str = "ordered-source";
pub const ORDERED_SOURCE_PROFILE_VERSION: (u32, u32) = (1, 0);
pub const CAUSAL_WORK_PROFILE_ID: &str = "causal-work";
pub const CAUSAL_WORK_PROFILE_VERSION: (u32, u32) = (1, 0);
pub const CAUSAL_WORK_STATUS_PROFILE_ID: &str = "causal-work-status";
pub const CAUSAL_WORK_STATUS_PROFILE_VERSION: (u32, u32) = (1, 0);

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PayloadRole {
    Input,
    Output,
    Event,
    Item,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SchemaDocument {
    pub operation_id: String,
    pub role: PayloadRole,
    pub schema_id: String,
    pub profile: String,
    pub declared_digest: Vec<u8>,
    pub utf8_json: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OperationMetadata {
    pub operation_id: String,
    pub semantic_version: String,
    pub output_mode: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SchemaAdmissionError {
    EmptyOperationId,
    EmptySchemaId,
    UnsupportedProfile,
    DuplicateSchema,
    DigestMismatch,
    MissingDeclaredDigest,
    InvalidDeclaredDigest,
    MissingHandshakeField,
    InvalidHandshakeField,
    MissingInputSchema,
    MissingOutputSchema,
    MissingItemSchema,
    ItemsProfileNotNegotiated,
    InvalidOutputModes,
    InvalidOperationVersion,
    InvalidDescriptor,
    MultipleOutputModes,
    InvalidSchema(ValidationError),
    Handshake(crate::HandshakeValidationError),
}

impl fmt::Display for SchemaAdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyOperationId => formatter.write_str("operation ID must not be empty"),
            Self::EmptySchemaId => formatter.write_str("schema ID must not be empty"),
            Self::UnsupportedProfile => formatter.write_str("schema profile is unsupported"),
            Self::DuplicateSchema => formatter.write_str("duplicate operation payload schema"),
            Self::MissingDeclaredDigest => {
                formatter.write_str("schema descriptor lacks a canonical digest")
            }
            Self::InvalidDeclaredDigest => {
                formatter.write_str("schema descriptor digest is not a 32-byte SHA-256 value")
            }
            Self::MissingHandshakeField => {
                formatter.write_str("wire handshake acknowledgment lacks a required field")
            }
            Self::InvalidHandshakeField => {
                formatter.write_str("wire handshake acknowledgment has an invalid field")
            }
            Self::MissingInputSchema => {
                formatter.write_str("operation descriptor lacks an input schema")
            }
            Self::MissingOutputSchema => {
                formatter.write_str("operation descriptor lacks an output schema")
            }
            Self::MissingItemSchema => {
                formatter.write_str("items operation descriptor lacks an item schema")
            }
            Self::ItemsProfileNotNegotiated => {
                formatter.write_str("operation-items 1.0 was not negotiated")
            }
            Self::InvalidOutputModes => {
                formatter.write_str("operation descriptor has no recognized output mode")
            }
            Self::InvalidOperationVersion => {
                formatter.write_str("operation descriptor semantic version must not be empty")
            }
            Self::InvalidDescriptor => {
                formatter.write_str("capability descriptor contains invalid schema metadata")
            }
            Self::MultipleOutputModes => {
                formatter.write_str("operation descriptor declares more than one output mode")
            }
            Self::DigestMismatch => {
                formatter.write_str("declared schema digest does not match canonical digest")
            }
            Self::InvalidSchema(error) => error.fmt(formatter),
            Self::Handshake(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for SchemaAdmissionError {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PayloadValidationError {
    MissingSchema,
    SchemaIdentityMismatch,
    ProfileMismatch,
    MissingDigest,
    DigestMismatch,
    InvalidPayload(ValidationError),
}

impl PayloadValidationError {
    pub fn cause(&self, role: PayloadRole) -> crate::CauseCategory {
        match self {
            Self::InvalidPayload(error) if error.class == ErrorClass::ResourceExhausted => {
                crate::CauseCategory::ResourceExhausted
            }
            _ if role == PayloadRole::Input => crate::CauseCategory::InvalidInput,
            _ => crate::CauseCategory::ProtocolError,
        }
    }
}

impl fmt::Display for PayloadValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingSchema => {
                formatter.write_str("no schema is admitted for this operation and payload role")
            }
            Self::SchemaIdentityMismatch => {
                formatter.write_str("payload schema ID does not match the admitted schema")
            }
            Self::ProfileMismatch => {
                formatter.write_str("payload schema profile does not match the admitted schema")
            }
            Self::MissingDigest => formatter.write_str("payload schema digest is required"),
            Self::DigestMismatch => {
                formatter.write_str("payload schema digest does not match the admitted schema")
            }
            Self::InvalidPayload(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for PayloadValidationError {}

#[derive(Clone, Debug)]
pub struct GenerationSchemas {
    generation_id: GenerationId,
    schemas: BTreeMap<(String, PayloadRole), CompiledSchema>,
    limits: Limits,
}

impl ValidatedHandshake {
    pub fn admit_schemas(
        &self,
        documents: impl IntoIterator<Item = SchemaDocument>,
        limits: Limits,
    ) -> Result<GenerationSchemas, SchemaAdmissionError> {
        GenerationSchemas::admit(self.generation_id().clone(), documents, limits)
    }

    pub fn accept_ready_with_schemas(
        &self,
        generation_id: &GenerationId,
        schemas: &GenerationSchemas,
    ) -> Result<(), ReadyError> {
        self.accept_ready(generation_id)?;
        if schemas.generation_id() != self.generation_id()
            || schemas.generation_id() != generation_id
        {
            return Err(ReadyError::WrongGeneration);
        }
        Ok(())
    }
}

impl InvocationLifecycle {
    pub fn dispatch_validated(
        &mut self,
        schemas: &GenerationSchemas,
        operation_id: &str,
        payload: &JsonPayload,
    ) -> Result<ValidatedJsonPayload, DispatchValidationError> {
        let validated = schemas
            .validate_payload(operation_id, PayloadRole::Input, payload)
            .map_err(DispatchValidationError::Payload)?;
        self.dispatch()
            .map_err(DispatchValidationError::Lifecycle)?;
        Ok(validated)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DispatchValidationError {
    Payload(PayloadValidationError),
    Lifecycle(crate::InvocationTransitionError),
}

impl fmt::Display for DispatchValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Payload(error) => error.fmt(formatter),
            Self::Lifecycle(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for DispatchValidationError {}

impl SchemaDocument {
    pub fn from_wire(
        operation_id: impl Into<String>,
        role: PayloadRole,
        document: wire::SchemaDocument,
    ) -> Result<Self, SchemaAdmissionError> {
        let digest = document
            .canonical_schema_digest
            .ok_or(SchemaAdmissionError::MissingDeclaredDigest)?;
        if digest.algorithm != "sha-256" || digest.value.len() != 32 {
            return Err(SchemaAdmissionError::InvalidDeclaredDigest);
        }
        Ok(Self {
            operation_id: operation_id.into(),
            role,
            schema_id: document.schema_id,
            profile: document.schema_profile,
            declared_digest: digest.value,
            utf8_json: document.utf8_json,
        })
    }
}

pub fn schemas_from_descriptor(
    descriptor: wire::CapabilityDescriptor,
) -> Result<
    (
        crate::ModuleDescriptor,
        Vec<SchemaDocument>,
        Vec<OperationMetadata>,
    ),
    SchemaAdmissionError,
> {
    let wire::CapabilityDescriptor {
        module_id,
        capabilities,
        operations,
        extensions,
        max_concurrency,
        ..
    } = descriptor;
    if max_concurrency == 0 {
        return Err(SchemaAdmissionError::InvalidDescriptor);
    }
    let mut schemas = Vec::new();
    let mut operation_metadata = Vec::new();
    let mut operation_ids = std::collections::BTreeSet::new();
    for operation in operations {
        let operation_id = operation.operation_id;
        if operation_id.is_empty() || !operation_ids.insert(operation_id.clone()) {
            return Err(SchemaAdmissionError::InvalidDescriptor);
        }
        let input = operation
            .input_schema
            .ok_or(SchemaAdmissionError::MissingInputSchema)?;
        let output = operation
            .output_schema
            .clone()
            .ok_or(SchemaAdmissionError::MissingOutputSchema)?;
        schemas.push(SchemaDocument::from_wire(
            operation_id.clone(),
            PayloadRole::Input,
            input,
        )?);
        let output =
            SchemaDocument::from_wire(operation_id.clone(), PayloadRole::Output, output.clone())?;
        if operation.output_modes.is_empty()
            || operation
                .output_modes
                .iter()
                .any(|mode| !matches!(mode.as_str(), "unary" | "events" | "items"))
        {
            return Err(SchemaAdmissionError::InvalidOutputModes);
        }
        if operation.output_modes.len() != 1 {
            return Err(SchemaAdmissionError::MultipleOutputModes);
        }
        if operation.semantic_version.trim().is_empty() {
            return Err(SchemaAdmissionError::InvalidOperationVersion);
        }
        let output_mode = operation.output_modes[0].clone();
        let has_event_mode = output_mode == "events";
        if output_mode == "items" {
            let item = operation
                .item_schema
                .ok_or(SchemaAdmissionError::MissingItemSchema)?;
            schemas.push(SchemaDocument::from_wire(
                operation_id.clone(),
                PayloadRole::Item,
                item,
            )?);
        }
        operation_metadata.push(OperationMetadata {
            operation_id: operation_id.clone(),
            semantic_version: operation.semantic_version,
            output_mode,
        });
        schemas.push(output.clone());
        if has_event_mode {
            schemas.push(SchemaDocument {
                role: PayloadRole::Event,
                ..output
            });
        }
    }
    let module_descriptor = crate::ModuleDescriptor {
        module_id,
        capabilities: capabilities
            .into_iter()
            .map(|capability| capability.capability_id)
            .collect(),
        extensions: extensions
            .into_iter()
            .map(|extension| crate::ExtensionVersion {
                id: extension.id,
                major: extension.major,
                minor: extension.minor,
                required: extension.required,
            })
            .collect(),
    };
    Ok((module_descriptor, schemas, operation_metadata))
}

pub fn handshake_ack_from_wire(
    ack: wire::HandshakeAck,
) -> Result<
    (
        crate::HandshakeAck,
        Vec<SchemaDocument>,
        Vec<OperationMetadata>,
    ),
    SchemaAdmissionError,
> {
    let protocol = ack
        .selected_protocol
        .ok_or(SchemaAdmissionError::MissingHandshakeField)?;
    let generation = ack
        .generation_id
        .ok_or(SchemaAdmissionError::MissingHandshakeField)?;
    let descriptor = ack
        .descriptor
        .ok_or(SchemaAdmissionError::MissingHandshakeField)?;
    let (descriptor, schemas, operation_metadata) = schemas_from_descriptor(descriptor)?;
    let generation_id = GenerationId::new(generation.value)
        .map_err(|_| SchemaAdmissionError::InvalidHandshakeField)?;
    Ok((
        crate::HandshakeAck {
            selected_protocol: crate::ProtocolVersion {
                major: protocol.major,
                minor: protocol.minor,
            },
            descriptor,
            generation_id,
        },
        schemas,
        operation_metadata,
    ))
}

#[derive(Clone, Debug)]
pub struct AdmittedGeneration {
    admission_identity: std::sync::Arc<()>,
    route_cancel_negotiated: bool,
    ordered_source_negotiated: bool,
    causal_work_negotiated: bool,
    causal_work_status_negotiated: bool,
    handshake: ValidatedHandshake,
    schemas: GenerationSchemas,
    operations: BTreeMap<String, OperationMetadata>,
    operation_media: BTreeMap<String, Vec<wire::MediaCapability>>,
    ready_generation: Option<GenerationId>,
}

impl AdmittedGeneration {
    /// True only for clones of the same admission, not a new handshake reusing wire IDs.
    pub fn same_admission(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.admission_identity, &other.admission_identity)
    }

    pub fn handshake(&self) -> &ValidatedHandshake {
        &self.handshake
    }

    pub fn schemas(&self) -> &GenerationSchemas {
        &self.schemas
    }

    pub fn operation(&self, operation_id: &str) -> Option<&OperationMetadata> {
        self.operations.get(operation_id)
    }

    pub fn has_item_operations(&self) -> bool {
        self.operations
            .values()
            .any(|operation| operation.output_mode == "items")
    }

    pub fn route_cancel_negotiated(&self) -> bool {
        self.route_cancel_negotiated
    }

    pub fn ordered_source_negotiated(&self) -> bool {
        self.ordered_source_negotiated
    }

    pub fn causal_work_negotiated(&self) -> bool {
        self.causal_work_negotiated
    }

    pub fn causal_work_status_negotiated(&self) -> bool {
        self.causal_work_status_negotiated
    }

    pub fn operation_media(&self, operation_id: &str) -> &[wire::MediaCapability] {
        self.operation_media
            .get(operation_id)
            .map_or(&[], Vec::as_slice)
    }

    pub fn accept_ready(&mut self, generation_id: &GenerationId) -> Result<(), ReadyError> {
        self.handshake
            .accept_ready_with_schemas(generation_id, &self.schemas)?;
        self.ready_generation = Some(generation_id.clone());
        Ok(())
    }

    pub fn accept_ready_wire(&mut self, ready: wire::Ready) -> Result<(), ReadyError> {
        let generation = ready.generation_id.ok_or(ReadyError::MissingGeneration)?;
        let generation_id =
            GenerationId::new(generation.value).map_err(|_| ReadyError::InvalidGeneration)?;
        self.accept_ready(&generation_id)
    }

    pub fn is_ready(&self) -> bool {
        self.ready_generation
            .as_ref()
            .is_some_and(|generation| generation == self.handshake.generation_id())
    }
}

pub fn admit_wire_handshake(
    ack: wire::HandshakeAck,
    supported_protocols: crate::ProtocolVersionRange,
    descriptor_policy: &crate::DescriptorPolicy,
    limits: Limits,
) -> Result<AdmittedGeneration, SchemaAdmissionError> {
    admit_wire_handshake_with_extensions(ack, supported_protocols, descriptor_policy, limits, &[])
}

fn admit_wire_handshake_with_extensions(
    mut ack: wire::HandshakeAck,
    supported_protocols: crate::ProtocolVersionRange,
    descriptor_policy: &crate::DescriptorPolicy,
    limits: Limits,
    offered_extensions: &[wire::ExtensionProfile],
) -> Result<AdmittedGeneration, SchemaAdmissionError> {
    let negotiated = |id, version| {
        selects_exact_profile(&ack.selected_extensions, id, version)
            && selects_exact_profile(offered_extensions, id, version)
            && descriptor_policy
                .supported_extensions
                .get(id)
                .is_some_and(|&(major, minor)| major == version.0 && minor >= version.1)
    };
    let items_selected = negotiated(OPERATION_ITEMS_PROFILE_ID, OPERATION_ITEMS_PROFILE_VERSION);
    let route_cancel_negotiated = negotiated(ROUTE_CANCEL_PROFILE_ID, ROUTE_CANCEL_PROFILE_VERSION);
    let ordered_source_negotiated =
        negotiated(ORDERED_SOURCE_PROFILE_ID, ORDERED_SOURCE_PROFILE_VERSION);
    let causal_work_negotiated = negotiated(CAUSAL_WORK_PROFILE_ID, CAUSAL_WORK_PROFILE_VERSION);
    let causal_work_status_negotiated = causal_work_negotiated
        && negotiated(
            CAUSAL_WORK_STATUS_PROFILE_ID,
            CAUSAL_WORK_STATUS_PROFILE_VERSION,
        );
    let operation_media = ack
        .descriptor
        .iter_mut()
        .flat_map(|descriptor| &mut descriptor.operations)
        .filter(|operation| !operation.media.is_empty())
        .map(|operation| {
            (
                operation.operation_id.clone(),
                std::mem::take(&mut operation.media),
            )
        })
        .collect();
    let (ack, documents, operations) = handshake_ack_from_wire(ack)?;
    let handshake = crate::validate_handshake(supported_protocols, descriptor_policy, ack)
        .map_err(SchemaAdmissionError::Handshake)?;
    if operations
        .iter()
        .any(|operation| operation.output_mode == "items")
        && !items_selected
    {
        return Err(SchemaAdmissionError::ItemsProfileNotNegotiated);
    }
    let schemas = handshake.admit_schemas(documents, limits)?;
    Ok(AdmittedGeneration {
        admission_identity: std::sync::Arc::new(()),
        route_cancel_negotiated,
        ordered_source_negotiated,
        causal_work_negotiated,
        causal_work_status_negotiated,
        handshake,
        schemas,
        operations: operations
            .into_iter()
            .map(|operation| (operation.operation_id.clone(), operation))
            .collect(),
        operation_media,
        ready_generation: None,
    })
}

fn selects_exact_profile(
    extensions: &[wire::ExtensionProfile],
    id: &str,
    version: (u32, u32),
) -> bool {
    let mut matching = extensions.iter().filter(|profile| profile.id == id);
    matching.next().is_some_and(|profile| {
        (profile.major, profile.minor) == version && matching.next().is_none()
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectAdmissionError {
    UnexpectedHandshakeAck,
    UnexpectedReady,
    UnexpectedFrameBody,
    MissingFrameField,
    InvalidFrameField,
    InvalidHandshakeFrame,
    FrameProtocolMismatch,
    FrameGenerationMismatch,
    Handshake(SchemaAdmissionError),
    Ready(ReadyError),
}

impl fmt::Display for ConnectAdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedHandshakeAck => {
                formatter.write_str("handshake acknowledgment is not expected in this state")
            }
            Self::UnexpectedReady => {
                formatter.write_str("Ready is not expected before successful handshake admission")
            }
            Self::UnexpectedFrameBody => {
                formatter.write_str("frame body is not expected during Connect admission")
            }
            Self::MissingFrameField => {
                formatter.write_str("Connect frame lacks a required header field")
            }
            Self::InvalidFrameField => {
                formatter.write_str("Connect frame has an invalid header field")
            }
            Self::InvalidHandshakeFrame => {
                formatter.write_str("Connect handshake frame body does not match its header")
            }
            Self::FrameProtocolMismatch => {
                formatter.write_str("Connect frame protocol does not match the negotiated protocol")
            }
            Self::FrameGenerationMismatch => formatter
                .write_str("Connect frame generation does not match the admitted generation"),
            Self::Handshake(error) => error.fmt(formatter),
            Self::Ready(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for ConnectAdmissionError {}

fn validate_frame_header(
    frame: &wire::ServerFrame,
    admitted: Option<(&str, crate::ProtocolVersion)>,
) -> Result<(), ConnectAdmissionError> {
    let protocol = frame
        .protocol
        .as_ref()
        .ok_or(ConnectAdmissionError::MissingFrameField)?;
    if crate::GenerationId::new(
        frame
            .connection_generation
            .as_ref()
            .ok_or(ConnectAdmissionError::MissingFrameField)?
            .value
            .clone(),
    )
    .is_err()
        || crate::OpaqueId::new(
            frame
                .message_id
                .as_ref()
                .ok_or(ConnectAdmissionError::MissingFrameField)?
                .value
                .clone(),
        )
        .is_err()
    {
        return Err(ConnectAdmissionError::InvalidFrameField);
    }
    if let Some((generation, selected_protocol)) = admitted {
        if protocol.major != selected_protocol.major || protocol.minor != selected_protocol.minor {
            return Err(ConnectAdmissionError::FrameProtocolMismatch);
        }
        if frame
            .connection_generation
            .as_ref()
            .is_none_or(|value| value.value != generation)
        {
            return Err(ConnectAdmissionError::FrameGenerationMismatch);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum ConnectAdmissionState {
    AwaitingAck,
    AwaitingReady(AdmittedGeneration),
    Ready(AdmittedGeneration),
    Failed,
}

#[derive(Clone, Debug)]
pub struct ConnectAdmission {
    supported_protocols: crate::ProtocolVersionRange,
    descriptor_policy: crate::DescriptorPolicy,
    limits: Limits,
    offered_extensions: Vec<wire::ExtensionProfile>,
    state: ConnectAdmissionState,
}

impl ConnectAdmission {
    pub fn new(
        supported_protocols: crate::ProtocolVersionRange,
        descriptor_policy: crate::DescriptorPolicy,
        limits: Limits,
    ) -> Self {
        Self {
            supported_protocols,
            descriptor_policy,
            limits,
            offered_extensions: Vec::new(),
            state: ConnectAdmissionState::AwaitingAck,
        }
    }

    /// Bind the exact extension list sent in this connection's Handshake.
    pub fn with_offered_extensions(
        mut self,
        offered_extensions: &[wire::ExtensionProfile],
    ) -> Self {
        self.set_offered_extensions(offered_extensions);
        self
    }

    /// Set the actual wire offer before admitting the peer's acknowledgment.
    pub fn set_offered_extensions(&mut self, offered_extensions: &[wire::ExtensionProfile]) {
        if matches!(self.state, ConnectAdmissionState::AwaitingAck) {
            self.offered_extensions = offered_extensions.to_vec();
        } else if self.admitted_generation().is_some_and(|generation| {
            generation.has_item_operations()
                || generation.route_cancel_negotiated()
                || generation.ordered_source_negotiated()
        }) {
            // Selections from another handshake cannot be carried over.
            self.fail();
        }
    }

    pub fn accept_handshake_ack(
        &mut self,
        ack: wire::HandshakeAck,
    ) -> Result<(), ConnectAdmissionError> {
        if !matches!(self.state, ConnectAdmissionState::AwaitingAck) {
            self.state = ConnectAdmissionState::Failed;
            return Err(ConnectAdmissionError::UnexpectedHandshakeAck);
        }
        match admit_wire_handshake_with_extensions(
            ack,
            self.supported_protocols,
            &self.descriptor_policy,
            self.limits.clone(),
            &self.offered_extensions,
        ) {
            Ok(admitted) => {
                self.state = ConnectAdmissionState::AwaitingReady(admitted);
                Ok(())
            }
            Err(error) => {
                self.state = ConnectAdmissionState::Failed;
                Err(ConnectAdmissionError::Handshake(error))
            }
        }
    }

    pub fn accept_ready(&mut self, ready: wire::Ready) -> Result<(), ConnectAdmissionError> {
        let validation = match &mut self.state {
            ConnectAdmissionState::AwaitingReady(admitted) => admitted
                .accept_ready_wire(ready)
                .map_err(ConnectAdmissionError::Ready),
            _ => {
                self.state = ConnectAdmissionState::Failed;
                return Err(ConnectAdmissionError::UnexpectedReady);
            }
        };
        if let Err(error) = validation {
            self.state = ConnectAdmissionState::Failed;
            return Err(error);
        }
        let ConnectAdmissionState::AwaitingReady(admitted) =
            std::mem::replace(&mut self.state, ConnectAdmissionState::Failed)
        else {
            unreachable!("Connect admission state is unchanged during Ready validation")
        };
        self.state = ConnectAdmissionState::Ready(admitted);
        Ok(())
    }

    pub fn accept_server_frame(
        &mut self,
        frame: wire::ServerFrame,
    ) -> Result<(), ConnectAdmissionError> {
        let result = self.accept_server_frame_inner(frame);
        if result.is_err() {
            self.state = ConnectAdmissionState::Failed;
        }
        result
    }

    fn accept_server_frame_inner(
        &mut self,
        frame: wire::ServerFrame,
    ) -> Result<(), ConnectAdmissionError> {
        use router_protocol::v1::server_frame::Body;

        let ack_frame_protocol = frame.protocol;
        let ack_frame_generation = frame.connection_generation.clone();
        let body = frame
            .body
            .clone()
            .ok_or(ConnectAdmissionError::UnexpectedFrameBody)?;
        match self.state {
            ConnectAdmissionState::AwaitingAck => match body {
                Body::HandshakeAck(ack) => {
                    validate_frame_header(&frame, None)?;
                    let frame_protocol = ack_frame_protocol
                        .as_ref()
                        .expect("frame protocol checked above");
                    let frame_generation = ack_frame_generation
                        .as_ref()
                        .expect("frame generation checked above");
                    let admitted = admit_wire_handshake_with_extensions(
                        ack,
                        self.supported_protocols,
                        &self.descriptor_policy,
                        self.limits.clone(),
                        &self.offered_extensions,
                    )
                    .map_err(ConnectAdmissionError::Handshake)?;
                    let selected_protocol = admitted.handshake().selected_protocol();
                    if frame_generation.value != admitted.handshake().generation_id().as_str() {
                        self.state = ConnectAdmissionState::Failed;
                        return Err(ConnectAdmissionError::FrameGenerationMismatch);
                    }
                    if frame_protocol.major != selected_protocol.major
                        || frame_protocol.minor != selected_protocol.minor
                    {
                        self.state = ConnectAdmissionState::Failed;
                        return Err(ConnectAdmissionError::FrameProtocolMismatch);
                    }
                    self.state = ConnectAdmissionState::AwaitingReady(admitted);
                    Ok(())
                }
                _ => Err(ConnectAdmissionError::UnexpectedFrameBody),
            },
            ConnectAdmissionState::AwaitingReady(_) => match body {
                Body::Ready(ready) => {
                    let generation = self
                        .admitted_generation()
                        .expect("awaiting Ready has an admitted generation")
                        .handshake()
                        .generation_id()
                        .to_string();
                    let protocol = self
                        .admitted_generation()
                        .expect("awaiting Ready has an admitted generation")
                        .handshake()
                        .selected_protocol();
                    validate_frame_header(&frame, Some((&generation, protocol)))?;
                    self.accept_ready(ready)
                }
                _ => Err(ConnectAdmissionError::UnexpectedFrameBody),
            },
            ConnectAdmissionState::Ready(_) | ConnectAdmissionState::Failed => {
                Err(ConnectAdmissionError::UnexpectedFrameBody)
            }
        }
    }

    pub fn validate_runtime_server_frame(
        &mut self,
        frame: wire::ServerFrame,
    ) -> Result<wire::ServerFrame, ConnectAdmissionError> {
        let result = self.validate_runtime_server_frame_inner(frame);
        if result.is_err() {
            self.state = ConnectAdmissionState::Failed;
        }
        result
    }

    fn validate_runtime_server_frame_inner(
        &self,
        frame: wire::ServerFrame,
    ) -> Result<wire::ServerFrame, ConnectAdmissionError> {
        use router_protocol::v1::server_frame::Body;

        let ConnectAdmissionState::Ready(admitted) = &self.state else {
            return Err(ConnectAdmissionError::UnexpectedFrameBody);
        };
        if frame.body.is_none() {
            return Err(ConnectAdmissionError::UnexpectedFrameBody);
        }
        if matches!(frame.body, Some(Body::HandshakeAck(_) | Body::Ready(_))) {
            return Err(ConnectAdmissionError::UnexpectedFrameBody);
        }
        let generation = admitted.handshake().generation_id().to_string();
        validate_frame_header(
            &frame,
            Some((&generation, admitted.handshake().selected_protocol())),
        )?;
        Ok(frame)
    }

    pub fn validate_runtime_client_frame(
        &mut self,
        frame: wire::ClientFrame,
    ) -> Result<wire::ClientFrame, ConnectAdmissionError> {
        let result = self.validate_runtime_client_frame_inner(frame);
        if result.is_err() {
            self.state = ConnectAdmissionState::Failed;
        }
        result
    }

    fn validate_runtime_client_frame_inner(
        &self,
        frame: wire::ClientFrame,
    ) -> Result<wire::ClientFrame, ConnectAdmissionError> {
        use router_protocol::v1::client_frame::Body;

        let ConnectAdmissionState::Ready(admitted) = &self.state else {
            return Err(ConnectAdmissionError::UnexpectedFrameBody);
        };
        if frame.body.is_none() {
            return Err(ConnectAdmissionError::UnexpectedFrameBody);
        }
        if matches!(frame.body, Some(Body::Handshake(_))) {
            return Err(ConnectAdmissionError::UnexpectedFrameBody);
        }
        let protocol = frame
            .protocol
            .as_ref()
            .ok_or(ConnectAdmissionError::MissingFrameField)?;
        let generation = frame
            .connection_generation
            .as_ref()
            .ok_or(ConnectAdmissionError::MissingFrameField)?;
        let message = frame
            .message_id
            .as_ref()
            .ok_or(ConnectAdmissionError::MissingFrameField)?;
        if crate::GenerationId::new(generation.value.clone()).is_err()
            || crate::OpaqueId::new(message.value.clone()).is_err()
        {
            return Err(ConnectAdmissionError::InvalidFrameField);
        }
        let selected = admitted.handshake().selected_protocol();
        if protocol.major != selected.major || protocol.minor != selected.minor {
            return Err(ConnectAdmissionError::FrameProtocolMismatch);
        }
        if generation.value != admitted.handshake().generation_id().to_string() {
            return Err(ConnectAdmissionError::FrameGenerationMismatch);
        }
        Ok(frame)
    }

    pub fn is_ready(&self) -> bool {
        matches!(self.state, ConnectAdmissionState::Ready(_))
    }

    pub fn fail(&mut self) {
        self.state = ConnectAdmissionState::Failed;
    }

    pub fn admitted_generation(&self) -> Option<&AdmittedGeneration> {
        match &self.state {
            ConnectAdmissionState::AwaitingReady(admitted)
            | ConnectAdmissionState::Ready(admitted) => Some(admitted),
            ConnectAdmissionState::AwaitingAck | ConnectAdmissionState::Failed => None,
        }
    }

    pub fn ready_generation(&self) -> Option<&AdmittedGeneration> {
        match &self.state {
            ConnectAdmissionState::Ready(admitted) => Some(admitted),
            ConnectAdmissionState::AwaitingAck
            | ConnectAdmissionState::AwaitingReady(_)
            | ConnectAdmissionState::Failed => None,
        }
    }
}

impl GenerationSchemas {
    pub fn admit(
        generation_id: GenerationId,
        documents: impl IntoIterator<Item = SchemaDocument>,
        limits: Limits,
    ) -> Result<Self, SchemaAdmissionError> {
        let mut schemas = BTreeMap::new();
        for document in documents {
            if document.operation_id.is_empty() {
                return Err(SchemaAdmissionError::EmptyOperationId);
            }
            if document.schema_id.is_empty() {
                return Err(SchemaAdmissionError::EmptySchemaId);
            }
            if document.profile != PROFILE_ID {
                return Err(SchemaAdmissionError::UnsupportedProfile);
            }
            let compiled =
                CompiledSchema::compile(document.schema_id, &document.utf8_json, &limits)
                    .map_err(SchemaAdmissionError::InvalidSchema)?;
            if document.declared_digest.as_slice() != compiled.digest {
                return Err(SchemaAdmissionError::DigestMismatch);
            }
            let key = (document.operation_id, document.role);
            if schemas.insert(key, compiled).is_some() {
                return Err(SchemaAdmissionError::DuplicateSchema);
            }
        }
        Ok(Self {
            generation_id,
            schemas,
            limits,
        })
    }

    pub fn generation_id(&self) -> &GenerationId {
        &self.generation_id
    }

    pub fn schema_identity(
        &self,
        operation_id: &str,
        role: PayloadRole,
    ) -> Option<(&str, &str, &[u8; 32])> {
        self.schemas
            .get(&(operation_id.to_owned(), role))
            .map(|schema| {
                (
                    schema.schema_id.as_ref(),
                    schema.profile.as_ref(),
                    &schema.digest,
                )
            })
    }

    pub fn validate_then_accept<T>(
        &self,
        operation_id: &str,
        role: PayloadRole,
        payload: &JsonPayload,
        accept: impl FnOnce(&ValidatedJsonPayload) -> T,
    ) -> Result<T, PayloadValidationError> {
        let validated = self.validate_payload(operation_id, role, payload)?;
        Ok(accept(&validated))
    }

    pub fn validate_payload(
        &self,
        operation_id: &str,
        role: PayloadRole,
        payload: &JsonPayload,
    ) -> Result<ValidatedJsonPayload, PayloadValidationError> {
        let schema = self
            .schemas
            .get(&(operation_id.to_owned(), role))
            .ok_or(PayloadValidationError::MissingSchema)?;
        if payload.schema_id != schema.schema_id.as_ref() {
            return Err(PayloadValidationError::SchemaIdentityMismatch);
        }
        if payload.schema_profile != schema.profile.as_ref() {
            return Err(PayloadValidationError::ProfileMismatch);
        }
        let Some(PayloadDigest { algorithm, value }) = &payload.schema_digest else {
            return Err(PayloadValidationError::MissingDigest);
        };
        if algorithm != "sha-256" || value.as_slice() != schema.digest {
            return Err(PayloadValidationError::DigestMismatch);
        }
        let value = schema
            .validate(&payload.utf8_json, &self.limits)
            .map_err(PayloadValidationError::InvalidPayload)?;
        Ok(ValidatedJsonPayload {
            generation_id: self.generation_id.clone(),
            operation_id: operation_id.to_owned(),
            role,
            schema_id: schema.schema_id.to_string(),
            schema_profile: schema.profile.to_string(),
            schema_digest: schema.digest,
            utf8_json: payload.utf8_json.clone(),
            value,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ValidatedJsonPayload {
    generation_id: GenerationId,
    operation_id: String,
    role: PayloadRole,
    schema_id: String,
    schema_profile: String,
    schema_digest: [u8; 32],
    utf8_json: Vec<u8>,
    value: serde_json::Value,
}

impl ValidatedJsonPayload {
    pub fn generation_id(&self) -> &GenerationId {
        &self.generation_id
    }
    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }
    pub fn role(&self) -> PayloadRole {
        self.role
    }
    pub fn schema_id(&self) -> &str {
        &self.schema_id
    }
    pub fn schema_profile(&self) -> &str {
        &self.schema_profile
    }
    pub fn schema_digest(&self) -> &[u8; 32] {
        &self.schema_digest
    }
    pub fn utf8_json(&self) -> &[u8] {
        &self.utf8_json
    }
    pub fn value(&self) -> &serde_json::Value {
        &self.value
    }
}

#[cfg(test)]
mod tests {
    use router_json_schema::Limits;

    use crate::{
        GenerationId, InvocationLifecycle, InvocationStage, JsonPayload, PayloadDigest, ReadyError,
    };

    use super::{
        GenerationSchemas, PayloadRole, PayloadValidationError, SchemaAdmissionError,
        SchemaDocument,
    };

    const SCHEMA: &[u8] = br#"{"$schema":"https://json-schema.org/draft/2020-12/schema","type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}"#;

    fn document(operation_id: &str, role: PayloadRole) -> SchemaDocument {
        let compiled =
            router_json_schema::CompiledSchema::compile("profile", SCHEMA, &Limits::default())
                .unwrap();
        SchemaDocument {
            operation_id: operation_id.to_owned(),
            role,
            schema_id: "profile".to_owned(),
            profile: router_json_schema::PROFILE_ID.to_owned(),
            declared_digest: compiled.digest.to_vec(),
            utf8_json: SCHEMA.to_vec(),
        }
    }

    fn payload(bytes: &[u8], digest: Vec<u8>) -> JsonPayload {
        JsonPayload {
            utf8_json: bytes.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            schema_digest: Some(PayloadDigest {
                algorithm: "sha-256".to_owned(),
                value: digest,
            }),
        }
    }

    fn admitted() -> GenerationSchemas {
        GenerationSchemas::admit(
            GenerationId::new("generation-1").unwrap(),
            [
                document("lookup", PayloadRole::Input),
                document("lookup", PayloadRole::Output),
                document("lookup", PayloadRole::Event),
            ],
            Limits::default(),
        )
        .unwrap()
    }

    #[test]
    fn schema_identity_is_checked_and_payload_is_pinned_to_generation() {
        let schemas = admitted();
        let identity = schemas
            .schema_identity("lookup", PayloadRole::Input)
            .unwrap();
        let validated = schemas
            .validate_payload(
                "lookup",
                PayloadRole::Input,
                &payload(br#"{"name":"Ada"}"#, identity.2.to_vec()),
            )
            .unwrap();
        assert_eq!(validated.generation_id().as_str(), "generation-1");
        assert_eq!(validated.value()["name"], "Ada");
        assert_eq!(validated.utf8_json(), br#"{"name":"Ada"}"#);

        let mut wrong = payload(br#"{"name":"Ada"}"#, identity.2.to_vec());
        wrong.schema_id = "other".to_owned();
        assert_eq!(
            schemas.validate_payload("lookup", PayloadRole::Input, &wrong),
            Err(PayloadValidationError::SchemaIdentityMismatch)
        );
    }

    #[test]
    fn invalid_input_fails_before_dispatch_and_output_maps_to_protocol_error() {
        let schemas = admitted();
        let digest = schemas
            .schema_identity("lookup", PayloadRole::Input)
            .unwrap()
            .2
            .to_vec();
        let error = schemas
            .validate_payload(
                "lookup",
                PayloadRole::Input,
                &payload(br#"{"unexpected":true}"#, digest),
            )
            .unwrap_err();
        assert_eq!(
            error.cause(PayloadRole::Input),
            crate::CauseCategory::InvalidInput
        );

        let digest = schemas
            .schema_identity("lookup", PayloadRole::Output)
            .unwrap()
            .2
            .to_vec();
        let error = schemas
            .validate_payload(
                "lookup",
                PayloadRole::Output,
                &payload(br#"{"unexpected":true}"#, digest),
            )
            .unwrap_err();
        assert_eq!(
            error.cause(PayloadRole::Output),
            crate::CauseCategory::ProtocolError
        );
    }

    #[test]
    fn protobuf_payload_conversion_preserves_schema_identity_digest_and_bytes() {
        let wire_payload = router_protocol::v1::JsonPayload {
            utf8_json: br#"{"name":"Ada"}"#.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            schema_digest: Some(router_protocol::v1::Digest {
                algorithm: "sha-256".to_owned(),
                value: vec![7; 32],
            }),
        };
        let payload = crate::JsonPayload::from(&wire_payload);
        assert_eq!(payload.utf8_json, wire_payload.utf8_json);
        assert_eq!(payload.schema_id, "profile");
        assert_eq!(payload.schema_profile, router_json_schema::PROFILE_ID);
        assert_eq!(payload.schema_digest.unwrap().value, vec![7; 32]);
    }

    #[test]
    fn payload_budget_exhaustion_maps_to_resource_exhausted() {
        let limits = Limits {
            payload_bytes: 1,
            ..Limits::default()
        };
        let compiled =
            router_json_schema::CompiledSchema::compile("profile", SCHEMA, &Limits::default())
                .unwrap();
        let document = SchemaDocument {
            operation_id: "lookup".to_owned(),
            role: PayloadRole::Input,
            schema_id: "profile".to_owned(),
            profile: router_json_schema::PROFILE_ID.to_owned(),
            declared_digest: compiled.digest.to_vec(),
            utf8_json: SCHEMA.to_vec(),
        };
        let schemas = GenerationSchemas::admit(
            GenerationId::new("generation-1").unwrap(),
            [document],
            limits,
        )
        .unwrap();
        let payload = payload(br#"{"name":"Ada"}"#, compiled.digest.to_vec());
        let error = schemas
            .validate_payload("lookup", PayloadRole::Input, &payload)
            .unwrap_err();
        assert_eq!(
            error.cause(PayloadRole::Input),
            crate::CauseCategory::ResourceExhausted
        );
    }

    #[test]
    fn output_and_event_acceptance_callbacks_run_only_after_validation() {
        use std::cell::Cell;

        let schemas = admitted();
        let count = Cell::new(0);
        let digest = schemas
            .schema_identity("lookup", PayloadRole::Output)
            .unwrap()
            .2
            .to_vec();
        let invalid = payload(br#"{"unexpected":true}"#, digest.clone());
        assert!(
            schemas
                .validate_then_accept("lookup", PayloadRole::Output, &invalid, |_| {
                    count.set(count.get() + 1);
                })
                .is_err()
        );
        assert_eq!(count.get(), 0);

        let valid = payload(br#"{"name":"Ada"}"#, digest);
        let accepted = schemas
            .validate_then_accept("lookup", PayloadRole::Output, &valid, |value| {
                count.set(count.get() + 1);
                assert_eq!(value.value()["name"], "Ada");
                value.schema_digest().to_vec()
            })
            .unwrap();
        assert_eq!(accepted.len(), 32);
        assert_eq!(count.get(), 1);

        let event_digest = schemas
            .schema_identity("lookup", PayloadRole::Event)
            .unwrap()
            .2
            .to_vec();
        let event = payload(br#"{"unexpected":true}"#, event_digest);
        assert!(
            schemas
                .validate_then_accept("lookup", PayloadRole::Event, &event, |_| {
                    count.set(count.get() + 1);
                })
                .is_err()
        );
        assert_eq!(count.get(), 1);
    }

    #[test]
    fn dispatch_validation_rejects_before_side_effect_and_before_lifecycle_dispatch() {
        let schemas = admitted();
        let digest = schemas
            .schema_identity("lookup", PayloadRole::Input)
            .unwrap()
            .2
            .to_vec();
        let invalid = payload(br#"{"unexpected":true}"#, digest.clone());
        let mut lifecycle = InvocationLifecycle::new();
        lifecycle.queue().unwrap();
        assert!(
            lifecycle
                .dispatch_validated(&schemas, "lookup", &invalid)
                .is_err()
        );
        assert_eq!(lifecycle.stage(), InvocationStage::Queued);

        let valid = payload(br#"{"name":"Ada"}"#, digest);
        assert!(
            lifecycle
                .dispatch_validated(&schemas, "lookup", &valid)
                .is_ok()
        );
        assert_eq!(lifecycle.stage(), InvocationStage::Dispatched);
    }

    #[test]
    fn connect_admission_enforces_ack_then_ready_once() {
        use super::{ConnectAdmission, ConnectAdmissionError};

        let mut admission = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        assert!(!admission.is_ready());
        let mut unexpected_ready = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        assert_eq!(
            unexpected_ready.accept_ready(router_protocol::v1::Ready {
                generation_id: None
            }),
            Err(ConnectAdmissionError::UnexpectedReady)
        );
        assert!(unexpected_ready.admitted_generation().is_none());
        assert!(
            unexpected_ready
                .accept_handshake_ack(wire_ack_fixture())
                .is_err()
        );
        assert!(admission.accept_handshake_ack(wire_ack_fixture()).is_ok());
        assert!(!admission.is_ready());
        assert!(admission.admitted_generation().is_some());
        let mut duplicate_ack = admission.clone();
        assert_eq!(
            duplicate_ack.accept_handshake_ack(wire_ack_fixture()),
            Err(ConnectAdmissionError::UnexpectedHandshakeAck)
        );
        assert!(!duplicate_ack.is_ready());
        assert!(
            admission
                .accept_ready(router_protocol::v1::Ready {
                    generation_id: Some(router_protocol::v1::Id {
                        value: "generation-1".to_owned(),
                    }),
                })
                .is_ok()
        );
        assert!(admission.is_ready());
        let mut duplicate_ready = admission.clone();
        assert_eq!(
            duplicate_ready.accept_ready(router_protocol::v1::Ready {
                generation_id: Some(router_protocol::v1::Id {
                    value: "generation-1".to_owned(),
                }),
            }),
            Err(ConnectAdmissionError::UnexpectedReady)
        );
        assert!(!duplicate_ready.is_ready());
    }

    fn wire_ack_fixture() -> router_protocol::v1::HandshakeAck {
        let compiled =
            router_json_schema::CompiledSchema::compile("profile", SCHEMA, &Limits::default())
                .unwrap();
        let schema_document = || router_protocol::v1::SchemaDocument {
            utf8_json: SCHEMA.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            canonical_schema_digest: Some(router_protocol::v1::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        };
        router_protocol::v1::HandshakeAck {
            selected_protocol: Some(router_protocol::v1::ProtocolVersion { major: 1, minor: 0 }),
            descriptor: Some(router_protocol::v1::CapabilityDescriptor {
                module_id: "module-a".to_owned(),
                implementation_name: "test".to_owned(),
                implementation_version: "1".to_owned(),
                capabilities: vec![router_protocol::v1::Capability {
                    capability_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                }],
                operations: vec![router_protocol::v1::OperationDescriptor {
                    operation_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                    input_schema: Some(schema_document()),
                    output_schema: Some(schema_document()),
                    output_modes: vec!["unary".to_owned()],
                    idempotent: false,
                    supports_cancel: false,
                    max_concurrency: 1,
                    media: vec![],
                    item_schema: None,
                }],
                extensions: vec![],
                max_concurrency: 1,
            }),
            generation_id: Some(router_protocol::v1::Id {
                value: "generation-1".to_owned(),
            }),
            selected_extensions: vec![],
        }
    }

    #[test]
    fn connect_admission_validates_server_frame_headers() {
        use super::{ConnectAdmission, ConnectAdmissionError};
        use router_protocol::v1::{Id, ProtocolVersion, ServerFrame, server_frame::Body};

        let mut admission = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        let server_frame = |body, generation: &str, protocol_minor| ServerFrame {
            protocol: Some(ProtocolVersion {
                major: 1,
                minor: protocol_minor,
            }),
            connection_generation: Some(Id {
                value: generation.to_owned(),
            }),
            message_id: Some(Id {
                value: "message-1".to_owned(),
            }),
            body: Some(body),
        };
        assert_eq!(
            admission.accept_server_frame(server_frame(
                Body::HandshakeAck(wire_ack_fixture()),
                "generation-1",
                0,
            )),
            Ok(())
        );
        assert_eq!(
            admission.accept_server_frame(server_frame(
                Body::Ready(router_protocol::v1::Ready {
                    generation_id: Some(Id {
                        value: "generation-1".to_owned(),
                    }),
                }),
                "generation-1",
                0,
            )),
            Ok(())
        );
        assert!(admission.is_ready());

        let mut mismatch = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        assert_eq!(
            mismatch.accept_server_frame(server_frame(
                Body::HandshakeAck(wire_ack_fixture()),
                "other-generation",
                0,
            )),
            Err(ConnectAdmissionError::FrameGenerationMismatch)
        );
        assert!(mismatch.admitted_generation().is_none());
    }

    #[test]
    fn runtime_frames_require_ready_and_matching_envelope() {
        use super::{ConnectAdmission, ConnectAdmissionError};
        use router_protocol::v1::{
            ClientFrame, Id, ProtocolVersion, ServerFrame, client_frame::Body as ClientBody,
            server_frame::Body as ServerBody,
        };

        let mut admission = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        let server = |body| ServerFrame {
            protocol: Some(ProtocolVersion { major: 1, minor: 0 }),
            connection_generation: Some(Id {
                value: "generation-1".to_owned(),
            }),
            message_id: Some(Id {
                value: "message-2".to_owned(),
            }),
            body: Some(body),
        };
        admission
            .accept_server_frame(server(ServerBody::HandshakeAck(wire_ack_fixture())))
            .unwrap();
        admission
            .accept_server_frame(server(ServerBody::Ready(router_protocol::v1::Ready {
                generation_id: Some(Id {
                    value: "generation-1".to_owned(),
                }),
            })))
            .unwrap();
        let client = |body| ClientFrame {
            protocol: Some(ProtocolVersion { major: 1, minor: 0 }),
            connection_generation: Some(Id {
                value: "generation-1".to_owned(),
            }),
            message_id: Some(Id {
                value: "client-message".to_owned(),
            }),
            body: Some(body),
        };
        assert!(
            admission
                .validate_runtime_client_frame(client(ClientBody::Invocation(
                    router_protocol::v1::Invocation::default(),
                )))
                .is_ok()
        );
        assert!(
            admission
                .validate_runtime_server_frame(server(ServerBody::Heartbeat(
                    router_protocol::v1::Heartbeat::default(),
                )))
                .is_ok()
        );

        let mut before_ready = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        assert_eq!(
            before_ready.validate_runtime_client_frame(client(ClientBody::Invocation(
                router_protocol::v1::Invocation::default(),
            ))),
            Err(ConnectAdmissionError::UnexpectedFrameBody)
        );
        assert!(before_ready.admitted_generation().is_none());

        assert_eq!(
            admission.validate_runtime_client_frame(ClientFrame {
                connection_generation: Some(Id {
                    value: "generation-2".to_owned(),
                }),
                ..client(ClientBody::Invocation(
                    router_protocol::v1::Invocation::default()
                ))
            }),
            Err(ConnectAdmissionError::FrameGenerationMismatch)
        );
        assert!(!admission.is_ready());
        assert!(admission.admitted_generation().is_none());

        let mut malformed = ConnectAdmission::new(
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            crate::DescriptorPolicy {
                configured_module_id: "module-a".to_owned(),
                allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
                required_capabilities: ["lookup".to_owned()].into_iter().collect(),
                supported_extensions: Default::default(),
                required_extensions: Default::default(),
            },
            Limits::default(),
        );
        malformed
            .accept_server_frame(server(ServerBody::HandshakeAck(wire_ack_fixture())))
            .unwrap();
        malformed
            .accept_server_frame(server(ServerBody::Ready(router_protocol::v1::Ready {
                generation_id: Some(Id {
                    value: "generation-1".to_owned(),
                }),
            })))
            .unwrap();
        assert_eq!(
            malformed.validate_runtime_server_frame(ServerFrame {
                message_id: None,
                ..server(ServerBody::Heartbeat(
                    router_protocol::v1::Heartbeat::default()
                ))
            }),
            Err(ConnectAdmissionError::MissingFrameField)
        );
        assert!(!malformed.is_ready());
        assert!(malformed.admitted_generation().is_none());
    }

    #[test]
    fn ready_wire_requires_valid_matching_generation() {
        let mut admitted = admitted_generation_fixture();
        let ready = |generation: Option<&str>| router_protocol::v1::Ready {
            generation_id: generation.map(|value| router_protocol::v1::Id {
                value: value.to_owned(),
            }),
        };
        assert_eq!(
            admitted.accept_ready_wire(ready(None)),
            Err(ReadyError::MissingGeneration)
        );
        assert_eq!(
            admitted.accept_ready_wire(ready(Some("bad\nvalue"))),
            Err(ReadyError::InvalidGeneration)
        );
        assert_eq!(
            admitted.accept_ready_wire(ready(Some("generation-2"))),
            Err(ReadyError::WrongGeneration)
        );
        assert!(!admitted.is_ready());
        assert_eq!(
            admitted.accept_ready_wire(ready(Some("generation-1"))),
            Ok(())
        );
        assert!(admitted.is_ready());
    }

    fn admitted_generation_fixture() -> super::AdmittedGeneration {
        let compiled =
            router_json_schema::CompiledSchema::compile("profile", SCHEMA, &Limits::default())
                .unwrap();
        let schema_document = || router_protocol::v1::SchemaDocument {
            utf8_json: SCHEMA.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            canonical_schema_digest: Some(router_protocol::v1::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        };
        let ack = router_protocol::v1::HandshakeAck {
            selected_protocol: Some(router_protocol::v1::ProtocolVersion { major: 1, minor: 0 }),
            descriptor: Some(router_protocol::v1::CapabilityDescriptor {
                module_id: "module-a".to_owned(),
                implementation_name: "test".to_owned(),
                implementation_version: "1".to_owned(),
                capabilities: vec![router_protocol::v1::Capability {
                    capability_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                }],
                operations: vec![router_protocol::v1::OperationDescriptor {
                    operation_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                    input_schema: Some(schema_document()),
                    output_schema: Some(schema_document()),
                    output_modes: vec!["unary".to_owned()],
                    idempotent: false,
                    supports_cancel: false,
                    max_concurrency: 1,
                    media: vec![],
                    item_schema: None,
                }],
                extensions: vec![],
                max_concurrency: 1,
            }),
            generation_id: Some(router_protocol::v1::Id {
                value: "generation-1".to_owned(),
            }),
            selected_extensions: vec![],
        };
        let policy = crate::DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
            required_capabilities: ["lookup".to_owned()].into_iter().collect(),
            supported_extensions: Default::default(),
            required_extensions: Default::default(),
        };
        super::admit_wire_handshake(
            ack,
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            &policy,
            Limits::default(),
        )
        .unwrap()
    }

    #[test]
    fn descriptor_adapter_rejects_unknown_output_mode_and_missing_schema() {
        let mut descriptor = router_protocol::v1::CapabilityDescriptor {
            module_id: "module-a".to_owned(),
            implementation_name: "test".to_owned(),
            implementation_version: "1".to_owned(),
            capabilities: vec![router_protocol::v1::Capability {
                capability_id: "lookup".to_owned(),
                semantic_version: "1.0".to_owned(),
            }],
            operations: vec![router_protocol::v1::OperationDescriptor {
                operation_id: "lookup".to_owned(),
                semantic_version: "1.0".to_owned(),
                input_schema: Some({
                    let compiled = router_json_schema::CompiledSchema::compile(
                        "profile",
                        SCHEMA,
                        &Limits::default(),
                    )
                    .unwrap();
                    router_protocol::v1::SchemaDocument {
                        utf8_json: SCHEMA.to_vec(),
                        schema_id: "profile".to_owned(),
                        schema_profile: router_json_schema::PROFILE_ID.to_owned(),
                        canonical_schema_digest: Some(router_protocol::v1::Digest {
                            algorithm: "sha-256".to_owned(),
                            value: compiled.digest.to_vec(),
                        }),
                    }
                }),
                output_schema: None,
                output_modes: vec!["future-mode".to_owned()],
                idempotent: false,
                supports_cancel: false,
                max_concurrency: 1,
                media: vec![],
                item_schema: None,
            }],
            extensions: vec![],
            max_concurrency: 1,
        };
        assert_eq!(
            super::schemas_from_descriptor(descriptor.clone()).unwrap_err(),
            SchemaAdmissionError::MissingOutputSchema
        );
        descriptor.operations[0].output_schema = descriptor.operations[0].input_schema.clone();
        assert_eq!(
            super::schemas_from_descriptor(descriptor.clone()).unwrap_err(),
            SchemaAdmissionError::InvalidOutputModes
        );
        descriptor.operations[0].output_modes = vec!["unary".to_owned(), "events".to_owned()];
        assert_eq!(
            super::schemas_from_descriptor(descriptor).unwrap_err(),
            SchemaAdmissionError::MultipleOutputModes
        );
    }

    #[test]
    fn complete_wire_handshake_admission_validates_descriptor_and_pins_schemas() {
        let compiled =
            router_json_schema::CompiledSchema::compile("profile", SCHEMA, &Limits::default())
                .unwrap();
        let schema_document = || router_protocol::v1::SchemaDocument {
            utf8_json: SCHEMA.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            canonical_schema_digest: Some(router_protocol::v1::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        };
        let wire_ack = router_protocol::v1::HandshakeAck {
            selected_protocol: Some(router_protocol::v1::ProtocolVersion { major: 1, minor: 0 }),
            descriptor: Some(router_protocol::v1::CapabilityDescriptor {
                module_id: "module-a".to_owned(),
                implementation_name: "test".to_owned(),
                implementation_version: "1".to_owned(),
                capabilities: vec![router_protocol::v1::Capability {
                    capability_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                }],
                operations: vec![router_protocol::v1::OperationDescriptor {
                    operation_id: "lookup".to_owned(),
                    semantic_version: "1.0".to_owned(),
                    input_schema: Some(schema_document()),
                    output_schema: Some(schema_document()),
                    output_modes: vec!["events".to_owned()],
                    idempotent: false,
                    supports_cancel: true,
                    max_concurrency: 1,
                    media: vec![],
                    item_schema: None,
                }],
                extensions: vec![],
                max_concurrency: 1,
            }),
            generation_id: Some(router_protocol::v1::Id {
                value: "generation-1".to_owned(),
            }),
            selected_extensions: vec![],
        };
        let policy = crate::DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: ["lookup".to_owned()].into_iter().collect(),
            required_capabilities: ["lookup".to_owned()].into_iter().collect(),
            supported_extensions: Default::default(),
            required_extensions: Default::default(),
        };
        let mut admitted = super::admit_wire_handshake(
            wire_ack,
            crate::ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 1,
            },
            &policy,
            Limits::default(),
        )
        .unwrap();
        assert_eq!(
            admitted.handshake().generation_id().as_str(),
            "generation-1"
        );
        let generation_id = admitted.handshake().generation_id().clone();
        assert_eq!(admitted.accept_ready(&generation_id), Ok(()));
        assert!(admitted.is_ready());
        assert_eq!(
            admitted.operation("lookup"),
            Some(&super::OperationMetadata {
                operation_id: "lookup".to_owned(),
                semantic_version: "1.0".to_owned(),
                output_mode: "events".to_owned(),
            })
        );
        assert_eq!(
            admitted
                .schemas()
                .schema_identity("lookup", PayloadRole::Event)
                .unwrap()
                .0,
            "profile"
        );
    }

    #[test]
    fn wire_descriptor_schemas_are_converted_and_compiled_before_ready() {
        let compiled =
            router_json_schema::CompiledSchema::compile("profile", SCHEMA, &Limits::default())
                .unwrap();
        let schema_document = || router_protocol::v1::SchemaDocument {
            utf8_json: SCHEMA.to_vec(),
            schema_id: "profile".to_owned(),
            schema_profile: router_json_schema::PROFILE_ID.to_owned(),
            canonical_schema_digest: Some(router_protocol::v1::Digest {
                algorithm: "sha-256".to_owned(),
                value: compiled.digest.to_vec(),
            }),
        };
        let descriptor = router_protocol::v1::CapabilityDescriptor {
            module_id: "module-a".to_owned(),
            implementation_name: "test".to_owned(),
            implementation_version: "1".to_owned(),
            capabilities: vec![router_protocol::v1::Capability {
                capability_id: "lookup".to_owned(),
                semantic_version: "1.0".to_owned(),
            }],
            operations: vec![router_protocol::v1::OperationDescriptor {
                operation_id: "lookup".to_owned(),
                semantic_version: "1.0".to_owned(),
                input_schema: Some(schema_document()),
                output_schema: Some(schema_document()),
                output_modes: vec!["events".to_owned()],
                idempotent: false,
                supports_cancel: true,
                max_concurrency: 1,
                media: vec![],
                item_schema: None,
            }],
            extensions: vec![],
            max_concurrency: 1,
        };
        let (module, documents, operations) = super::schemas_from_descriptor(descriptor).unwrap();
        assert_eq!(module.module_id, "module-a");
        assert_eq!(documents.len(), 3);
        assert_eq!(operations[0].operation_id, "lookup");
        assert_eq!(operations[0].semantic_version, "1.0");
        assert_eq!(operations[0].output_mode, "events");
        assert_eq!(
            documents
                .iter()
                .map(|document| document.role)
                .collect::<std::collections::BTreeSet<_>>(),
            std::collections::BTreeSet::from([
                PayloadRole::Input,
                PayloadRole::Output,
                PayloadRole::Event
            ])
        );
        let schemas = GenerationSchemas::admit(
            GenerationId::new("generation-1").unwrap(),
            documents,
            Limits::default(),
        )
        .unwrap();
        assert!(
            schemas
                .schema_identity("lookup", PayloadRole::Event)
                .is_some()
        );
    }

    #[test]
    fn handshake_requires_matching_compiled_schemas_before_ready() {
        use crate::{
            DescriptorPolicy, ExtensionVersion, HandshakeAck, ModuleDescriptor, ProtocolVersion,
            ProtocolVersionRange, ReadyError, validate_handshake,
        };
        use std::collections::{BTreeMap, BTreeSet};

        let policy = DescriptorPolicy {
            configured_module_id: "module-a".to_owned(),
            allowed_capabilities: BTreeSet::new(),
            required_capabilities: BTreeSet::new(),
            supported_extensions: BTreeMap::new(),
            required_extensions: BTreeMap::new(),
        };
        let handshake = validate_handshake(
            ProtocolVersionRange {
                major: 1,
                min_minor: 0,
                max_minor: 0,
            },
            &policy,
            HandshakeAck {
                selected_protocol: ProtocolVersion { major: 1, minor: 0 },
                descriptor: ModuleDescriptor {
                    module_id: "module-a".to_owned(),
                    capabilities: vec![],
                    extensions: vec![ExtensionVersion {
                        id: "optional".to_owned(),
                        major: 1,
                        minor: 0,
                        required: false,
                    }],
                },
                generation_id: GenerationId::new("generation-1").unwrap(),
            },
        )
        .unwrap();
        let schemas = handshake
            .admit_schemas([document("lookup", PayloadRole::Input)], Limits::default())
            .unwrap();
        assert_eq!(
            handshake.accept_ready_with_schemas(handshake.generation_id(), &schemas),
            Ok(())
        );

        let wrong_generation = GenerationSchemas::admit(
            GenerationId::new("generation-2").unwrap(),
            [document("lookup", PayloadRole::Input)],
            Limits::default(),
        )
        .unwrap();
        assert_eq!(
            handshake.accept_ready_with_schemas(handshake.generation_id(), &wrong_generation),
            Err(ReadyError::WrongGeneration)
        );
    }

    #[test]
    fn admission_rejects_bad_digest_duplicates_and_unsupported_profile() {
        let generation = GenerationId::new("generation-1").unwrap();
        let mut bad_digest = document("lookup", PayloadRole::Input);
        bad_digest.declared_digest[0] ^= 0xff;
        assert_eq!(
            GenerationSchemas::admit(generation.clone(), [bad_digest], Limits::default())
                .unwrap_err(),
            SchemaAdmissionError::DigestMismatch
        );

        assert_eq!(
            GenerationSchemas::admit(
                generation.clone(),
                [
                    document("lookup", PayloadRole::Input),
                    document("lookup", PayloadRole::Input)
                ],
                Limits::default()
            )
            .unwrap_err(),
            SchemaAdmissionError::DuplicateSchema
        );

        let mut unsupported = document("lookup", PayloadRole::Input);
        unsupported.profile = "other".to_owned();
        assert_eq!(
            GenerationSchemas::admit(generation, [unsupported], Limits::default()).unwrap_err(),
            SchemaAdmissionError::UnsupportedProfile
        );
    }
}
