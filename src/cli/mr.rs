//! `gled mr`: merge request commands.

use anyhow::Result;
use clap::Subcommand;

use super::Ctx;
use super::scaffold::{self, NewArgs};
use crate::doc::Kind;
use crate::exit::Exit;

#[derive(Debug, Subcommand)]
pub enum MrCmd {
    /// Scaffold mrs/new/<slug>.md; `gled push` creates the merge request
    New {
        /// Title of the merge request
        title: Option<String>,
        /// Source branch (must exist on GitLab when pushing)
        #[arg(long)]
        source: Option<String>,
        /// Target branch (default: the project's default branch)
        #[arg(long)]
        target: Option<String>,
    },
}

pub fn run(ctx: &Ctx, cmd: MrCmd) -> Result<Exit> {
    match cmd {
        MrCmd::New {
            title,
            source,
            target,
        } => scaffold::run(
            ctx,
            Kind::Mr,
            NewArgs {
                title,
                source,
                target,
            },
        ),
    }
}
