//! `gled issue`: issue commands.

use anyhow::Result;
use clap::Subcommand;

use super::Ctx;
use super::scaffold::{self, NewArgs};
use crate::doc::Kind;
use crate::exit::Exit;

#[derive(Debug, Subcommand)]
pub enum IssueCmd {
    /// Scaffold issues/new/<slug>.md; `gled push` creates the issue
    New {
        /// Title of the issue
        title: Option<String>,
    },
}

pub fn run(ctx: &Ctx, cmd: IssueCmd) -> Result<Exit> {
    match cmd {
        IssueCmd::New { title } => scaffold::run(
            ctx,
            Kind::Issue,
            NewArgs {
                title,
                source: None,
                target: None,
            },
        ),
    }
}
