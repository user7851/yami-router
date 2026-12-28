#![forbid(unsafe_code)]

pub mod link_next {
    tonic::include_proto!("yami.router.v2");
}

/// The new transition wire contract. It is separate from the historical v2
/// module so a release cannot accidentally expose both protocols as one API.
pub mod transition {
    tonic::include_proto!("yami.router.transition");
}
