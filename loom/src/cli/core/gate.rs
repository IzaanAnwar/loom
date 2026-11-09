use clap::{ArgGroup, Subcommand};

use super::text;
use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::gate;
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum GateCmd {
    /// Exit 5 while a gate for the transition is open.
    #[command(group(ArgGroup::new("subject").required(true).args(["work", "pr"])))]
    Check {
        #[arg(long)]
        work: Option<String>,
        #[arg(long)]
        pr: Option<String>,
        #[arg(long)]
        before: GateFor,
    },
}

pub fn run(app: &mut App, cmd: GateCmd) -> Result<Out> {
    let GateCmd::Check { work, pr, before } = cmd;
    let g = app.read(|r, ctx| gate::check(r, ctx, work.as_deref(), pr.as_deref(), before))?;
    let text = if g.ok {
        format!("No open {before} gate.")
    } else {
        format!("Open {before} gates:\n{}", text::lines(&g.open, text::decision_line, ""))
    };
    let exit = if g.ok { 0 } else { 5 };
    Ok(Out::new(&g, text)?.exit(exit))
}
