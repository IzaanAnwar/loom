//! `loom throttle`: full throttle's status; `throttle full [--for 12h]` (the owner, with his system check) and
//! `throttle off` (anyone).

use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::config::Config;
use crate::domain::model::{Source, Throttle};
use crate::domain::ops::throttle;
use crate::error::Result;

#[derive(Debug, Subcommand)]
pub enum ThrottleCmd {
    /// Turn full throttle on: in repos under your own logins (`self.github_logins`) and the organisations they
    /// belong to (less `self.github_skip_orgs`), agents merge their reviewed PRs and deploy to QA without asking you;
    /// money UI, failed checks, critical acts and asks still wait. Asks your system check.
    Full {
        /// How long: a duration (`12h`, `2d`), an RFC 3339 time, or a date; 24h without it, 7 days at most.
        #[arg(long = "for")]
        until: Option<String>,
    },
    /// Turn full throttle off: the owner's waits come back.
    Off,
    /// Whether full throttle is on, until when, and what it covers.
    Status,
}

pub fn run(app: &mut App, cmd: Option<ThrottleCmd>) -> Result<Out> {
    let t = match cmd.unwrap_or(ThrottleCmd::Status) {
        ThrottleCmd::Full { until } => {
            refresh_orgs(app, Source::Cli)?;
            let until = until.map(|u| super::grant::parse_until(&u, app.clock.now())).transpose()?;
            Some(app.write(Source::Cli, |tx, ctx| throttle::on(tx, ctx, until))?)
        }
        ThrottleCmd::Off => {
            let was = app.write(Source::Cli, throttle::off)?;
            let text =
                if was.is_some() { "Full throttle off: the owner's waits are back." } else { "Full throttle was off." };
            return Out::new(&serde_json::json!({"on": false, "was": was}), text);
        }
        ThrottleCmd::Status => {
            refresh_orgs(app, Source::Cli)?;
            app.read(|r, ctx| throttle::active(r, ctx.now))?
        }
    };
    let reach = app.read(|r, ctx| throttle::reach(r, ctx.cfg, t.as_ref()))?;
    let json = serde_json::json!({"on": t.is_some(), "throttle": t, "reach": reach});
    Out::new(&json, text(&app.cfg, t.as_ref(), &reach))
}

/// Asks GitHub for the organisations of each login in force not read within the hour, and keeps them. Never for a
/// test database; a failed read keeps the organisations read before and is shown with them.
pub fn refresh_orgs(app: &mut App, source: Source) -> Result<()> {
    if !crate::gh::orgs::may_ask() {
        return Ok(());
    }
    let stale = app.read(|r, ctx| throttle::stale_logins(r, ctx.cfg, ctx.now))?;
    if stale.is_empty() {
        return Ok(());
    }
    let host = app.cfg.gh.host.clone();
    let read: Vec<_> = stale
        .into_iter()
        .map(|login| {
            let orgs = crate::gh::orgs::of_login(&host, &login);
            (login, orgs)
        })
        .collect();
    app.write(source, |tx, ctx| throttle::record_memberships(tx, ctx.now, &read))
}

fn text(cfg: &Config, t: Option<&Throttle>, reach: &throttle::Reach) -> String {
    let mut out = match t {
        Some(t) => throttle::line(cfg, t),
        None => "Full throttle off: merges in repos you didn't give agents, the look at customer UI and critical asks \
                 wait for you. `loom throttle full [--for 12h]` turns it on."
            .into(),
    };
    for m in &reach.memberships {
        let orgs: Vec<String> =
            m.orgs.iter().map(|o| if o.on { o.name.clone() } else { format!("{} (off)", o.name) }).collect();
        let orgs = if orgs.is_empty() { "no organisations known".to_string() } else { orgs.join(", ") };
        let failed = m.error.as_deref().map(|e| format!(" (last read failed: {e})")).unwrap_or_default();
        out.push_str(&format!("\n  {}: {orgs}{failed}", m.login));
    }
    out
}
