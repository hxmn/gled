//! Build metadata: embedded changelog and the `gled --agents` writer.

pub mod agents;
pub mod changelog;

/// The running gled version (`CARGO_PKG_VERSION`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
