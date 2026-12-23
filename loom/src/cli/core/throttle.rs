//! `loom throttle`: full throttle's status; `throttle full [--for 12h]` (the owner, with his system check) and
//! `throttle off` (anyone).

use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::domain::model::{Source, Throttle};
use crate::domain::ops::throttle;
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum ThrottleCmd {
    /// Turn full throttle on: in repos under your own logins (`self.github_logins`) agents merge their reviewed PRs
    /// and deploy to QA without asking you; money UI, failed checks, critical acts and asks still wait. Asks your
    /// system check.
    Full {
        /// How long: a duration (`12h`, `2d`), an RFC 3339 time, or a date; 24h without it, 7 days at most.
        #[arg(long = "for")]
        until: Option<String>,
    },
    /// Turn full throttle off: the owner's waits come back.
    Off,
    /// Whether full throttle is on, and until when.
    Status,
}

pub fn run(app: &mut App, cmd: Option<ThrottleCmd>) -> Result<Out> {
    let t = match cmd.unwrap_or(ThrottleCmd::Status) {
        ThrottleCmd::Full { until } => {
            let until = until.map(|u| super::grant::parse_until(&u, app.clock.now())).transpose()?;
            Some(app.write(Source::Cli, |tx, ctx| throttle::on(tx, ctx, until))?)
        }
        ThrottleCmd::Off => {
            let was = app.write(Source::Cli, throttle::off)?;
            let text =
                if was.is_some() { "Full throttle off: the owner's waits are back." } else { "Full throttle was off." };
            return Out::new(&serde_json::json!({"on": false, "was": was}), text);
        }
        ThrottleCmd::Status => app.read(|r, ctx| throttle::active(r, ctx.now))?,
    };
    Out::new(&serde_json::json!({"on": t.is_some(), "throttle": t}), text(t.as_ref()))
}

fn text(t: Option<&Throttle>) -> String {
    match t {
        Some(t) => throttle::line(t),
        None => "Full throttle off: merges in repos you didn't give agents, the look at customer UI and critical asks \
                 wait for you. `loom throttle full [--for 12h]` turns it on."
            .into(),
    }
}
