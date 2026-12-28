//! gled — GitLab EDitor.
//!
//! The binary is a thin wrapper over this library; see `docs/plans/PLAN-0001-gled-v1-roadmap.md` for the
//! architecture.

pub mod actions;
pub mod api;
pub mod auth;
pub mod changes;
pub mod cli;
pub mod config;
pub mod doc;
pub mod exit;
pub mod files;
pub mod follow;
pub mod git;
pub mod init;
pub mod list;
pub mod logging;
pub mod merge;
pub mod meta;
pub mod output;
pub mod push;
pub mod remove;
pub mod report;
pub mod secret;
pub mod session;
pub mod status;
pub mod store;
pub mod sync;
pub mod ui;
pub mod workspace;
