use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::domain::model::{ClaimHow, ClaimKind, Source};
use crate::domain::ops::{area, claim, names, session};
use crate::error::{Error, Result};

fn kind_target(what: &str, target: Option<String>) -> Result<(ClaimKind, String)> {
    let kind: ClaimKind = what.parse()?;
    let target = target.ok_or_else(|| Error::usage(format!("which {what}? loom session claim {what} <target>")))?;
    Ok((kind, target))
}

#[derive(Debug, Subcommand)]
pub enum SessionCmd {
    /// Make this session the one owner actions without a target go to.
    ClaimOrchestrator {
        #[arg(long)]
        session: Option<String>,
    },
    List,
    /// The owner puts a session to rest: broadcasts wait as a digest; only direct and owner messages, or new work,
    /// wake it.
    Rest {
        session: String,
    },
    /// The owner sets a session to work as a teammate's GitHub login: their PRs count as its own for the PR
    /// guard. `--clear` ends it. Proven at the terminal (Touch ID or the password).
    WorkAs {
        session: String,
        login: Option<String>,
        #[arg(long, conflicts_with = "login")]
        clear: bool,
    },
    /// Wake a resting session; its held broadcasts arrive as one digest.
    Wake {
        session: String,
    },
    /// Name a session for the board ("landing navbar", "loom builder").
    Name {
        name: String,
        #[arg(long)]
        session: Option<String>,
    },
    /// Claim a PR (URL), a work item or a branch (`pr|work|branch TARGET`), or an area (`repo:NAME [GLOB]`):
    /// another session pushing, opening a PR or merging there is warned. Another live session's claim is refused.
    Claim {
        /// pr, work, branch, or repo:NAME.
        what: String,
        /// The PR, item or branch; for repo:NAME, an optional path glob.
        target: Option<String>,
        #[arg(long)]
        session: Option<String>,
    },
    /// Drop a claim (this session's own, or any as the owner).
    #[command(alias = "unclaim")]
    Release {
        /// pr, work, branch, or repo:NAME.
        what: String,
        target: Option<String>,
    },
    /// The live session that owns a PR, a work item or a branch.
    Owner {
        kind: ClaimKind,
        target: String,
    },
    /// Claims, all or one session's (`--areas`: the area claims that hold, as JSON too).
    Claims {
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        areas: bool,
    },
}

pub fn run(app: &mut App, cmd: SessionCmd) -> Result<Out> {
    match cmd {
        SessionCmd::ClaimOrchestrator { session: flag } => {
            let id = app.session(flag)?;
            let s = app.write(Source::Cli, |tx, ctx| session::claim_orchestrator(tx, ctx, &id))?;
            Out::new(&s, format!("{} is the orchestrator", s.id))
        }
        SessionCmd::List => {
            let ss = app.read(|r, _| session::list(r))?;
            let text: Vec<String> = ss
                .iter()
                .map(|s| {
                    let o = if s.is_orchestrator { " (orchestrator)" } else { "" };
                    format!("{} last seen {}{o} {}", s.id, s.last_seen_at, s.cwd.as_deref().unwrap_or(""))
                })
                .collect();
            Out::new(&ss, if text.is_empty() { "No live sessions.".to_string() } else { text.join("\n") })
        }
        SessionCmd::Rest { session: spec } => {
            let s = app.write(Source::Cli, |tx, ctx| {
                let id = crate::domain::ops::msg::resolve_session(&*tx, ctx, &spec)?;
                session::rest(tx, ctx, &id)
            })?;
            Out::new(&s, format!("{spec} is resting: only direct and owner messages, or new work, wake it."))
        }
        SessionCmd::WorkAs { session: spec, login, clear } => {
            if login.is_none() && !clear {
                return Err(Error::usage("which login? `loom session work-as <session> <login>`, or --clear"));
            }
            app.write(Source::Cli, |tx, ctx| {
                let id = crate::domain::ops::msg::resolve_session(&*tx, ctx, &spec)?;
                session::work_as(tx, ctx, &id, login.as_deref())
            })?;
            let text = match &login {
                Some(l) => format!("{spec} works as {l}: their PRs count as its own"),
                None => format!("{spec} works as you again"),
            };
            Out::new(&serde_json::json!({"session": spec, "login": login}), text)
        }
        SessionCmd::Wake { session: spec } => {
            let s = app.write(Source::Cli, |tx, ctx| {
                let id = crate::domain::ops::msg::resolve_session(&*tx, ctx, &spec)?;
                session::wake(tx, ctx, &id, "the owner woke it")
            })?;
            Out::new(&s, format!("{spec} is awake; its held broadcasts arrive as one digest."))
        }
        SessionCmd::Name { name, session: flag } => {
            let is_agent = app.caller.agent_id.is_some();
            app.write(Source::Cli, |tx, ctx| {
                if let Some(run) = names::caller_agent(tx, ctx)? {
                    if flag.is_some() {
                        return Err(Error::refused("a subagent can only rename its own handle"));
                    }
                    let handle = names::name_agent(tx, ctx, &run, &name)?;
                    return Out::new(&serde_json::json!({"run": run.id, "handle": handle}), format!("Now called {handle}"));
                }
                if is_agent {
                    return Err(Error::refused("no subagent run is registered for this caller"));
                }
                let s = claim::name_session(tx, ctx, flag.as_deref(), &name)?;
                Out::new(&s, format!("{} is \"{}\"", s.id, s.name.as_deref().unwrap_or_default()))
            })
        }
        SessionCmd::Claim { what, target, session: flag } if what.starts_with("repo:") => {
            let c =
                app.write(Source::Cli, |tx, ctx| area::claim(tx, ctx, &what, target.as_deref(), flag.as_deref()))?;
            Out::new(&c, format!("{} claimed by {}", c.label(), c.session_id))
        }
        SessionCmd::Claim { what, target, session: flag } => {
            let (kind, target) = kind_target(&what, target)?;
            let c = app.write(Source::Cli, |tx, ctx| {
                claim::claim(tx, ctx, kind, &target, ClaimHow::Explicit, flag.as_deref())
            })?;
            let text = match &c {
                Some(c) => format!("{} {} claimed by {}", c.kind, c.target, c.session_id),
                None => format!("{target} is shared; not claimed"),
            };
            Out::new(&c, text)
        }
        SessionCmd::Release { what, target } if what.starts_with("repo:") => {
            let gone = app.write(Source::Cli, |tx, ctx| area::unclaim(tx, ctx, &what, target.as_deref()))?;
            Out::new(&serde_json::json!({ "released": gone }), if gone { "released" } else { "not claimed" })
        }
        SessionCmd::Release { what, target } => {
            let (kind, target) = kind_target(&what, target)?;
            let gone = app.write(Source::Cli, |tx, ctx| claim::release(tx, ctx, kind, &target))?;
            Out::new(&serde_json::json!({ "released": gone }), if gone { "released" } else { "not claimed" })
        }
        SessionCmd::Owner { kind, target } => {
            let o = app.read(|r, ctx| claim::owner(r, ctx.now, kind, &target))?;
            let text = match &o {
                Some(o) => format!("{} ({})", o.claim.session_id, o.session_name.as_deref().unwrap_or("unnamed")),
                None => "no live session claims it".to_string(),
            };
            Out::new(&o, text)
        }
        SessionCmd::Claims { session: flag, areas: true } => {
            let all = app.read(|r, ctx| area::active(r, ctx.now, flag.as_deref()))?;
            let text: Vec<String> = all
                .iter()
                .map(|a| {
                    let state = if a.live { "live".to_string() } else { format!("lapses {}", a.lapses_at) };
                    format!("{} {} ({state})", a.claim.session_id, a.claim.label())
                })
                .collect();
            Out::new(&all, if text.is_empty() { "No area claims.".to_string() } else { text.join("\n") })
        }
        SessionCmd::Claims { session: flag, .. } => {
            let (cs, areas) =
                app.read(|r, ctx| Ok((r.claims(flag.as_deref())?, area::active(r, ctx.now, flag.as_deref())?)))?;
            let mut text: Vec<String> =
                cs.iter().map(|c| format!("{} {} {} ({})", c.session_id, c.kind, c.target, c.how)).collect();
            text.extend(areas.iter().map(|a| format!("{} {} (area)", a.claim.session_id, a.claim.label())));
            Out::new(&cs, if text.is_empty() { "No claims.".to_string() } else { text.join("\n") })
        }
    }
}
