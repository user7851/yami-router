use router_protocol::v1 as wire;

use crate::GenerationId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleHealthState {
    Starting,
    Connecting,
    Handshaking,
    Ready,
    Serving,
    Draining,
    Stopping,
    Stopped,
    Failed,
}

impl ModuleHealthState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Connecting => "connecting",
            Self::Handshaking => "handshaking",
            Self::Ready => "ready",
            Self::Serving => "serving",
            Self::Draining => "draining",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }

    pub const fn is_ready(self) -> bool {
        matches!(self, Self::Ready | Self::Serving)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModuleHealth {
    state: ModuleHealthState,
    generation_id: Option<GenerationId>,
}

impl ModuleHealth {
    pub const fn new(state: ModuleHealthState, generation_id: Option<GenerationId>) -> Self {
        Self {
            state,
            generation_id,
        }
    }

    pub const fn state(&self) -> ModuleHealthState {
        self.state
    }

    pub const fn generation_id(&self) -> Option<&GenerationId> {
        self.generation_id.as_ref()
    }

    pub fn to_wire_response(&self) -> wire::HealthResponse {
        wire::HealthResponse {
            ready: self.state.is_ready(),
            state: self.state.as_str().to_owned(),
            generation_id: self.generation_id.as_ref().map(|generation| wire::Id {
                value: generation.as_str().to_owned(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ModuleHealth, ModuleHealthState};
    use crate::GenerationId;

    #[test]
    fn ready_and_serving_project_as_ready_with_the_generation() {
        let generation = GenerationId::new("generation-17").unwrap();
        for state in [ModuleHealthState::Ready, ModuleHealthState::Serving] {
            let response = ModuleHealth::new(state, Some(generation.clone())).to_wire_response();
            assert!(response.ready);
            assert_eq!(response.state, state.as_str());
            assert_eq!(response.generation_id.unwrap().value, "generation-17");
        }
    }

    #[test]
    fn pre_ready_states_project_as_not_ready_without_a_generation() {
        for state in [
            ModuleHealthState::Starting,
            ModuleHealthState::Connecting,
            ModuleHealthState::Handshaking,
        ] {
            let response = ModuleHealth::new(state, None).to_wire_response();
            assert!(!response.ready);
            assert_eq!(response.state, state.as_str());
            assert!(response.generation_id.is_none());
        }
    }

    #[test]
    fn draining_and_terminal_states_are_not_ready() {
        for state in [
            ModuleHealthState::Draining,
            ModuleHealthState::Stopping,
            ModuleHealthState::Stopped,
            ModuleHealthState::Failed,
        ] {
            let response =
                ModuleHealth::new(state, Some(GenerationId::new("generation-17").unwrap()))
                    .to_wire_response();
            assert!(!response.ready);
            assert_eq!(response.state, state.as_str());
            assert_eq!(response.generation_id.unwrap().value, "generation-17");
        }
    }

    #[test]
    fn readiness_requires_ready_or_serving_state_not_just_generation() {
        let health = ModuleHealth::new(
            ModuleHealthState::Handshaking,
            Some(GenerationId::new("generation-17").unwrap()),
        );
        assert!(!health.to_wire_response().ready);
    }
}
