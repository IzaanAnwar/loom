use clap::Args;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::briefing;
use crate::error::Result;

#[derive(Debug, Args)]
pub struct BriefArgs {
    /// Defaults to this session.
    #[arg(long)]
    pub session: Option<String>,
    /// Don't move the "seen" cursor or mark the messages read.
    #[arg(long)]
    pub peek: bool,
}

pub fn brief(app: &mut App, args: BriefArgs) -> Result<Out> {
    let session = args.session.or_else(|| app.caller.session_id.clone());
    let b = app.write(Source::Cli, |tx, ctx| {
        let b = briefing::brief(tx, ctx, session.as_deref(), !args.peek)?;
        if !args.peek {
            let shown = briefing::lines(&*tx, &b, ctx.now, None)?;
            briefing::ack_shown(tx, ctx, &b, &shown)?;
        }
        Ok(b)
    })?;
    let text = b.text.clone();
    Out::new(&b, text)
}
