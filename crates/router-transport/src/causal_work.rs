//! Connect framing for negotiated module-originated causal work.

use router_core::{ConnectRuntime, OpaqueId, RuntimeFrameError};

use crate::{ConnectSender, wire, wire::server_frame::Body};

/// Optional causal-work profiles offered by the Rust Connect client, including
/// through `ConnectTransport::open_remote`. Neither mode attests the peer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CausalWorkOptIn {
    CreateAndBranch,
    WithStatusAndCancel,
}

impl CausalWorkOptIn {
    fn profiles(self) -> impl Iterator<Item = (&'static str, (u32, u32))> {
        let base = (
            router_core::CAUSAL_WORK_PROFILE_ID,
            router_core::CAUSAL_WORK_PROFILE_VERSION,
        );
        let status = (
            router_core::CAUSAL_WORK_STATUS_PROFILE_ID,
            router_core::CAUSAL_WORK_STATUS_PROFILE_VERSION,
        );
        std::iter::once(base).chain((self == Self::WithStatusAndCancel).then_some(status))
    }

    /// Allow the same profiles in the configured module's descriptor policy.
    /// Selection remains optional for legacy peers.
    pub fn allow_in(self, policy: &mut router_core::DescriptorPolicy) {
        for (id, version) in self.profiles() {
            policy.supported_extensions.insert(id.into(), version);
        }
    }

    pub(crate) fn offer(self, handshake: &mut wire::Handshake) {
        for (id, (major, minor)) in self.profiles() {
            if !handshake.extensions.iter().any(|profile| profile.id == id) {
                handshake.extensions.push(wire::ExtensionProfile {
                    id: id.into(),
                    major,
                    minor,
                    required: false,
                });
            }
        }
    }
}

/// A frame validated on its original Connect. Only the attached owner can
/// convert its untrusted causal IDs into an execution capability.
#[derive(Clone, Debug, PartialEq)]
pub struct Incoming {
    pub(crate) message_id: wire::Id,
    pub(crate) request_id: wire::Id,
    pub(crate) request: Request,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Request {
    Branches(wire::BranchGroupRequest),
    Child(wire::CreateRuntime),
    Status { cancel: bool },
}

impl Incoming {
    pub(crate) fn is_status(&self) -> bool {
        matches!(self.request, Request::Status { .. })
    }
}

pub(crate) fn handles(frame: &wire::ServerFrame) -> bool {
    matches!(
        frame.body,
        Some(
            Body::BranchGroupRequest(_)
                | Body::CreateRuntime(_)
                | Body::RuntimeQuery(_)
                | Body::RuntimeCancel(_)
        )
    )
}

pub(crate) fn receive(
    frame: wire::ServerFrame,
    runtime: &mut ConnectRuntime,
    source: &ConnectSender,
    status_enabled: bool,
) -> Result<Incoming, RuntimeFrameError> {
    let frame = runtime
        .admission_mut()
        .validate_runtime_server_frame(frame)
        .map_err(RuntimeFrameError::Admission)?;
    let Some(generation) = source
        .verified(runtime)
        .filter(|ready| ready.causal_work_negotiated())
    else {
        return Err(RuntimeFrameError::UnsupportedRuntimeFrame);
    };
    let (request_id, request) = match frame.body {
        Some(Body::BranchGroupRequest(request)) => {
            (request.group_id.clone(), Request::Branches(request))
        }
        Some(Body::CreateRuntime(request)) => (request.request_id.clone(), Request::Child(request)),
        Some(Body::RuntimeQuery(request))
            if status_enabled && generation.causal_work_status_negotiated() =>
        {
            (request.task_id, Request::Status { cancel: false })
        }
        Some(Body::RuntimeCancel(request))
            if status_enabled && generation.causal_work_status_negotiated() =>
        {
            (request.task_id, Request::Status { cancel: true })
        }
        Some(Body::RuntimeQuery(_) | Body::RuntimeCancel(_)) => {
            return Err(RuntimeFrameError::UnsupportedRuntimeFrame);
        }
        _ => return Err(RuntimeFrameError::UnexpectedFrameBody),
    };
    Ok(Incoming {
        message_id: frame
            .message_id
            .ok_or(RuntimeFrameError::InvalidInvocationId)?,
        request_id: request_id
            .filter(|id| OpaqueId::new(&id.value).is_ok())
            .ok_or(RuntimeFrameError::InvalidInvocationId)?,
        request,
    })
}
