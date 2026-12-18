use clap::{Args, Subcommand};

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::{inbox, wait};
use crate::error::Result;

/// `inbox [--session S]` lists; `inbox ack` and `inbox adopt` act.
#[derive(Debug, Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct InboxArgs {
    /// Defaults to LOOM_SESSION.
    #[arg(long)]
    pub session: Option<String>,
    #[command(subcommand)]
    pub cmd: Option<InboxCmd>,
}

#[derive(Debug, Subcommand)]
pub enum InboxCmd {
    Ack {
        #[arg(required = true)]
        seqs: Vec<i64>,
        #[arg(long)]
        session: Option<String>,
    },
    /// Take over undelivered items whose session is gone.
    Adopt {
        #[arg(long)]
        session: Option<String>,
    },
}

pub fn run(app: &mut App, args: InboxArgs) -> Result<Out> {
    match args.cmd {
        None => {
            let s = app.session(args.session)?;
            // The session's detached waits are settled first, their processes and ports probed outside the write.
            let waits = app.read(|r, _| wait::unsettled(r, Some(&s)))?;
            let detached = waits.iter().filter(|w| w.detached).map(|w| &w.trigger);
            let probes = wait::Probes::take(detached, &wait::ThisMachine, app.clock.now());
            let items = app.write(Source::Cli, |tx, ctx| {
                wait::settle_session(tx, ctx, &s, &probes)?;
                inbox::list(tx, ctx, &s)
            })?;
            let text: Vec<String> = items.iter().map(|i| format!("{} {}", i.seq, i.text)).collect();
            Out::new(&items, if text.is_empty() { "Inbox empty.".to_string() } else { text.join("\n") })
        }
        Some(InboxCmd::Ack { seqs, session }) => {
            let s = app.session(session)?;
            let a = app.write(Source::Cli, |tx, ctx| inbox::ack(tx, ctx, &s, &seqs))?;
            Out::new(&a, format!("Acked {}", a.acked.len()))
        }
        Some(InboxCmd::Adopt { session }) => {
            let s = app.session(session)?;
            let a = app.write(Source::Cli, |tx, ctx| inbox::adopt(tx, ctx, &s))?;
            Out::new(&a, format!("Adopted {}", a.adopted.len()))
        }
    }
}
