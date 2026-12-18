#![allow(dead_code)]

pub mod delay_layer;
pub mod delay_server;
pub mod error;
pub mod not_tcp;
pub mod server;

// TODO: remove once done converting to new support server?
#[allow(unused)]
pub static DEFAULT_USER_AGENT: &str =
    concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

/// Keep connection establishment pending without relying on a host dropping packets.
pub struct PendingResolver;

impl uv_reqwest::dns::Resolve for PendingResolver {
    fn resolve(&self, _name: uv_reqwest::dns::Name) -> uv_reqwest::dns::Resolving {
        Box::pin(std::future::pending())
    }
}
