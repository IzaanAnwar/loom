//! `loom owner`: the owner's unlock window and how often loom asked for his proof; `loom owner lock` ends the window.

use clap::Subcommand;
use serde_json::json;

use crate::cli::app::{App, Out};
use crate::domain::model::Source;
use crate::domain::ops::owner_proof;
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum OwnerCmd {
    /// Whether one proof has unlocked everyday owner acts on this Mac, until when, and the prompts per day.
    Status,
    /// End the unlock window now: the next owner act asks again.
    Lock,
}

pub fn run(app: &mut App, cmd: Option<OwnerCmd>) -> Result<Out> {
    match cmd.unwrap_or(OwnerCmd::Status) {
        OwnerCmd::Status => {
            let s = app.read(|r, ctx| owner_proof::status(r, ctx.cfg, ctx.now))?;
            let mut lines = vec![match s.unlocked_until {
                Some(u) => {
                    format!("Owner: unlocked until {u} (one proof lasts {}; `loom owner lock` ends it)", s.unlock_for)
                }
                None => format!(
                    "Owner: locked; the next everyday owner act asks once and unlocks them for {} (critical acts ask \
                     every time)",
                    s.unlock_for
                ),
            }];
            for d in &s.days {
                lines.push(format!(
                    "  {}  {} prompt(s), {} critical; {} command(s) on the open window",
                    d.day, d.asked, d.critical, d.on_window
                ));
            }
            Out::new(&s, lines.join("\n"))
        }
        OwnerCmd::Lock => {
            // Anyone may lock: it only takes the owner's window away.
            let was = crate::owner::lock();
            Out::new(
                &json!({"locked": true, "was_open": was}),
                if was { "Locked: the next owner act asks again." } else { "Already locked." },
            )
        }
    }
}

/// Records the owner proofs this process took (`owner.proof`), after its command, whatever it did. Opens the database
/// only when there is something to record, and never creates one.
pub fn record_proofs() {
    let proofs = crate::owner::take_proofs();
    if proofs.is_empty() || !App::db_exists() {
        return;
    }
    let done =
        App::open(false).and_then(|mut app| app.write(Source::Cli, |tx, ctx| owner_proof::record(tx, ctx, &proofs)));
    if let Err(e) = done {
        crate::errln!("loom: the owner proofs this command took were not recorded: {}", e.message);
    }
}
