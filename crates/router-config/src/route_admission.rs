use crate::{InvocationAdmissionError, PinnedExecution, PinnedRouteExecution};
use router_core::{AdmittedGeneration, JsonPayload, PayloadValidationError, ValidatedJsonPayload};

/// Source facts supplied by the router's trusted dispatcher.
///
/// The generation must come from the authenticated incoming session, and the
/// operation from router-owned causal state bound to that session. Neither is
/// taken from a request or its causal references. Holding an `AdmittedGeneration`
/// alone does not authenticate a session or authorize an operation.
pub struct TrustedRouteSource<'a> {
    generation: &'a AdmittedGeneration,
    operation_id: &'a str,
}

impl<'a> TrustedRouteSource<'a> {
    /// The dispatcher attests to the provenance described on this type.
    pub fn new(generation: &'a AdmittedGeneration, operation_id: &'a str) -> Self {
        Self {
            generation,
            operation_id,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RouteAdmissionError {
    SourceNotReady,
    SourceGenerationNotPinned,
    SourceNotAllowed,
    Destination(InvocationAdmissionError),
    InvalidInput(PayloadValidationError),
}

/// A configured destination and the exact input validated for its pinned generation.
/// This result does not schedule dispatch or establish session liveness.
pub struct AdmittedRouteRequest {
    route: PinnedRouteExecution,
    input: ValidatedJsonPayload,
}

impl AdmittedRouteRequest {
    pub fn route(&self) -> &PinnedRouteExecution {
        &self.route
    }

    pub fn input(&self) -> &ValidatedJsonPayload {
        &self.input
    }
}

impl std::fmt::Debug for AdmittedRouteRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdmittedRouteRequest")
            .field("route_id", &self.route.route_id())
            .finish_non_exhaustive()
    }
}

impl PinnedExecution {
    /// Checks a module-originated request against this execution's pinned config.
    ///
    /// The dispatcher must obtain this pin from the authorized causal scope and
    /// assign a router-owned target invocation ID. `route_id` and `input` are the
    /// only request fields needed here. This check does not resolve causal scope,
    /// authorize runtime access, or verify that either connection is still live.
    pub fn admit_route_request(
        &self,
        source: TrustedRouteSource<'_>,
        route_id: &str,
        input: &JsonPayload,
    ) -> Result<AdmittedRouteRequest, RouteAdmissionError> {
        if !source.generation.is_ready() {
            return Err(RouteAdmissionError::SourceNotReady);
        }
        let handshake = source.generation.handshake();
        let source_module = handshake.descriptor().module_id();
        if !self.module(source_module).is_some_and(|pinned| {
            pinned.admitted().handshake().generation_id() == handshake.generation_id()
        }) {
            return Err(RouteAdmissionError::SourceGenerationNotPinned);
        }

        let rule = &self
            .snapshot()
            .route(route_id)
            .ok_or_else(|| {
                RouteAdmissionError::Destination(InvocationAdmissionError::UnknownRoute {
                    route_id: route_id.to_owned(),
                })
            })?
            .definition;
        if rule.source_module != source_module || rule.source_operation != source.operation_id {
            return Err(RouteAdmissionError::SourceNotAllowed);
        }

        let route = self
            .pin_destination(rule)
            .map_err(RouteAdmissionError::Destination)?;
        let input = route
            .validate_input(input)
            .map_err(RouteAdmissionError::InvalidInput)?;
        Ok(AdmittedRouteRequest { route, input })
    }
}
