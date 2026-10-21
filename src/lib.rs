//! gled — GitLab EDitor.
//!
//! The binary is a thin wrapper over this library; see `docs/plans/0001-gled-v1-roadmap.md` for the
//! architecture.

pub mod cli;
pub mod config;
pub mod exit;
pub mod logging;
pub mod meta;
pub mod output;
pub mod store;
pub mod workspace;
