use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::clock::{Ts, parse_duration};
use crate::domain::model::{Grant, Source};
use crate::domain::ops::grant;
use crate::error::{Error, Result};

#[derive(Debug, Subcommand)]
pub enum GrantCmd {
    /// Let agents pass the owner-only checks (imports, serve and ui, gates, moves), recorded as theirs.
    FullAccess {
        /// A duration (`12h`, `7d`), an RFC 3339 time, or a date (`2026-11-05`, from 00:00 UTC).
        #[arg(long)]
        until: Option<String>,
    },
    /// End the active grant.
    Revoke,
    /// The newest grant, active or not.
    Status,
}

pub fn run(app: &mut App, cmd: GrantCmd) -> Result<Out> {
    let g = match cmd {
        GrantCmd::FullAccess { until } => {
            let until = until.map(|u| parse_until(&u, app.clock.now())).transpose()?;
            Some(app.write(Source::Cli, |tx, ctx| grant::give(tx, ctx, until))?)
        }
        GrantCmd::Revoke => app.write(Source::Cli, grant::revoke)?,
        GrantCmd::Status => app.read(|r, ctx| grant::latest(r, ctx.now))?,
    };
    let text = line(g.as_ref());
    Out::new(&g, text)
}

pub(crate) fn parse_until(s: &str, now: Ts) -> Result<Ts> {
    if s.starts_with(|c: char| c.is_ascii_digit()) && s.len() == 10 && s.as_bytes()[4] == b'-' {
        return format!("{s}T00:00:00Z").parse();
    }
    if let Ok(d) = parse_duration(s) {
        return Ok(now.plus(d));
    }
    s.parse().map_err(|_| Error::usage(format!("--until takes a duration, an RFC 3339 time or a date, not {s:?}")))
}

pub fn line(g: Option<&Grant>) -> String {
    match g {
        None => "Agents: no full access (never granted).".into(),
        Some(g) if g.active => {
            let until = g.until.map(|u| format!(" until {u}")).unwrap_or_default();
            format!("Agents: full access since {}, by {}{until} (grant {}).", g.granted_at, g.granted_by, g.id)
        }
        Some(g) => match (&g.revoked_by, g.revoked_at) {
            (Some(by), Some(at)) => format!("Agents: no full access (revoked {at} by {by})."),
            _ => format!("Agents: no full access (expired {}).", g.until.map(|u| u.to_string()).unwrap_or_default()),
        },
    }
}
