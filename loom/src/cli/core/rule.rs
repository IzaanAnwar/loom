use clap::Subcommand;

use crate::cli::app::{App, Out};
use crate::domain::model::*;
use crate::domain::ops::{cockpit, proven, rule, settings};
use crate::error::Result;
use crate::store::DecisionQuery;

#[derive(Debug, Subcommand)]
pub enum RuleCmd {
    /// Record an owner rule, in the owner's words (`--source`). The owner's is in force at once; an agent's is
    /// proposed until the owner confirms it. `--when` words plus `--answer` let it answer the questions it covers.
    Add {
        text: String,
        #[arg(long)]
        source: String,
        /// all, loom, or repo:<key>.
        #[arg(long, default_value = "all")]
        scope: String,
        #[arg(long = "when", num_args = 1..)]
        when_words: Vec<String>,
        #[arg(long)]
        answer: Option<String>,
    },
    /// The rules in force and proposed (`--all` adds retired ones).
    List {
        #[arg(long)]
        all: bool,
    },
    /// The owner puts a proposed rule in force.
    Confirm { id: String },
    /// Retire a rule that no longer holds.
    Retire {
        id: String,
        #[arg(long)]
        why: String,
    },
    /// Propose rules from a memory index (`- [title](file) — rule` lines), one per title, near-duplicates dropped;
    /// prints them unless `--apply`, which records each as proposed for the owner to confirm on the Rules page.
    Seed {
        file: std::path::PathBuf,
        #[arg(long)]
        apply: bool,
    },
}

pub fn run(app: &mut App, cmd: RuleCmd) -> Result<Out> {
    match cmd {
        RuleCmd::Add { text, source, scope, when_words, answer } => {
            let n = rule::NewRule { text, source, scope, when_words, answer, proposed: false };
            let r = app.write(Source::Cli, |tx, ctx| rule::add(tx, ctx, &n))?;
            let next = if r.status == RuleStatus::Proposed {
                format!("\nnext: the owner confirms it on the board's Rules page or with `loom rule confirm {}`", r.id)
            } else {
                String::new()
            };
            Out::new(&r, format!("{}{next}", rule::line(&r)))
        }
        RuleCmd::List { all } => {
            let rules = app.read(|r, _| rule::list(r, all))?;
            let text = if rules.is_empty() {
                "No rules yet. next: `loom rule add \"<rule>\" --source \"<the owner's words>\"`".to_string()
            } else {
                rules.iter().map(rule::line).collect::<Vec<_>>().join("\n")
            };
            Out::new(&rules, text)
        }
        RuleCmd::Confirm { id } => {
            let r = app.write(Source::Cli, |tx, ctx| rule::confirm(tx, ctx, &id))?;
            Out::new(&r, rule::line(&r))
        }
        RuleCmd::Retire { id, why } => {
            let r = app.write(Source::Cli, |tx, ctx| rule::retire(tx, ctx, &id, &why))?;
            Out::new(&r, format!("{} retired: {why}", r.id))
        }
        RuleCmd::Seed { file, apply } => {
            let md = crate::cli::app::read_text(&file)?;
            let proposed = rule::from_memory(&md);
            if !apply {
                let lines: Vec<String> = proposed.iter().map(|n| format!("- {}", n.text)).collect();
                let text = format!(
                    "{} rule(s) from {}; `--apply` records them:\n{}",
                    lines.len(),
                    file.display(),
                    lines.join("\n")
                );
                let texts: Vec<&str> = proposed.iter().map(|n| n.text.as_str()).collect();
                return Out::new(&texts, text);
            }
            let added = app.write(Source::Cli, |tx, ctx| {
                let mut out = Vec::new();
                for n in &proposed {
                    match rule::add(tx, ctx, n) {
                        Ok(r) => out.push(r),
                        Err(e) if e.code == crate::error::ErrorCode::Refused => {}
                        Err(e) => return Err(e),
                    }
                }
                Ok(out)
            })?;
            Out::new(&added, format!("{} rule(s) recorded; the rest were already there.", added.len()))
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum SettingCmd {
    /// Every runtime setting, its value and where it came from.
    List,
    /// Change one (the owner's); `--default` goes back to loom.toml's.
    Set {
        key: String,
        value: Option<String>,
        #[arg(long)]
        default: bool,
        #[arg(long)]
        why: Option<String>,
    },
    /// Add entries to a list setting; the owner confirms only the entries added.
    Add {
        key: String,
        #[arg(required = true)]
        entries: Vec<String>,
        #[arg(long)]
        why: Option<String>,
    },
    /// Remove entries from a list setting; the owner confirms only the entries removed.
    Rm {
        key: String,
        #[arg(required = true)]
        entries: Vec<String>,
        #[arg(long)]
        why: Option<String>,
    },
}

pub fn setting(app: &mut App, cmd: SettingCmd) -> Result<Out> {
    match cmd {
        SettingCmd::List => {
            let all = app.read(|r, ctx| settings::list(r, ctx.cfg))?;
            let text: Vec<String> = all.iter().map(setting_line).collect();
            Out::new(&all, text.join("\n"))
        }
        SettingCmd::Set { key, value, default, why } => {
            if value.is_none() && !default {
                return Err(crate::error::Error::usage("give a value, or --default to go back to loom.toml's"));
            }
            let value = if default { None } else { value };
            change_setting(app, &key, settings::Edit::To(value.as_deref()), why.as_deref())
        }
        SettingCmd::Add { key, entries, why } => {
            change_setting(app, &key, settings::Edit::Add(&entries.join(",")), why.as_deref())
        }
        SettingCmd::Rm { key, entries, why } => {
            change_setting(app, &key, settings::Edit::Remove(&entries.join(",")), why.as_deref())
        }
    }
}

/// Makes `edit` to `key`. A repo grant changes only once the owner saw the change, each repo added or taken away:
/// his proof of an agent's command, or his own terminal's system check. GitHub gives the id of a repo loom synced no
/// PR of, before he is asked and again for the write.
fn change_setting(app: &mut App, key: &str, edit: settings::Edit, why: Option<&str>) -> Result<Out> {
    if !settings::needs_confirmation(key) {
        let s = app.write(Source::Cli, |tx, ctx| settings::change(tx, ctx, key, edit, why))?;
        return Out::new(&s, setting_line(&s));
    }
    let agent = app.read(|_, ctx| Ok(ctx.actor.kind == ActorKind::Agent))?;
    let ids = repo_ids(app, key, edit)?;
    let Some(confirmation) = app.read(|r, ctx| settings::confirmation(r, ctx.cfg, key, edit, &ids))? else {
        let s = app.read(|r, ctx| settings::unchanged(r, ctx.cfg, key, edit))?;
        return Out::new(&s, setting_line(&s));
    };
    let act = crate::owner::Act::of_key(key);
    let proven = match agent {
        true => Some(proven::Proven::by(confirmation.words.clone(), None, &|w| crate::owner::prove_fresh(act, w))?),
        false => {
            crate::owner::prove_act(act, &confirmation.words)?;
            None
        }
    };
    let ids_after = repo_ids(app, key, edit)?;
    let confirmed = settings::Confirmed { confirmation: &confirmation, proven: proven.as_ref(), ids_after: &ids_after };
    let s = app.write(Source::Cli, |tx, ctx| settings::set_confirmed(tx, ctx, key, edit, why, &confirmed))?;
    Out::new(&s, setting_line(&s))
}

/// GitHub's ids for the repos `edit` names: the synced PRs', else GitHub's own, read outside any transaction.
fn repo_ids(app: &mut App, key: &str, edit: settings::Edit) -> Result<crate::domain::ops::merge::RepoIds> {
    app.read(|r, ctx| settings::grant_ids(r, ctx.cfg, key, edit))?.complete(crate::gh::repo_id)
}

fn setting_line(s: &settings::Setting) -> String {
    let from = match (&s.set_by, s.set_at) {
        (Some(by), Some(at)) => {
            format!("set by {by} {at}{}", s.why.as_ref().map(|w| format!(": {w}")).unwrap_or_default())
        }
        _ => "default".into(),
    };
    format!("{:<26} {:<12} {from}", s.key, s.value)
}

#[derive(Debug, clap::Args)]
pub struct NowArgs {
    #[command(subcommand)]
    pub cmd: Option<NowCmd>,
}

#[derive(Debug, Subcommand)]
pub enum NowCmd {
    /// You are away: a session's question waits for your answer on the Now page (up to `cockpit.hold`) before
    /// its terminal pop-up shows.
    Away {
        #[arg(long = "for", default_value = "12h")]
        duration: String,
    },
    /// You are back at the terminal: questions pop up at once again.
    Back,
}

/// `loom now`: what waits on the owner, the cockpit's queue, oldest first.
pub fn now(app: &mut App, a: NowArgs) -> Result<Out> {
    match a.cmd {
        Some(NowCmd::Away { duration }) => {
            let until = app.clock.now().plus(crate::clock::parse_duration(&duration)?);
            let p = app.write(Source::Cli, |tx, ctx| cockpit::set_away(tx, ctx, Some(until)))?;
            Out::new(&p, format!("Away until {until}: questions wait for the Now page first."))
        }
        Some(NowCmd::Back) => {
            let p = app.write(Source::Cli, |tx, ctx| cockpit::set_away(tx, ctx, None))?;
            Out::new(&p, "Back: questions pop up in the terminal at once.")
        }
        None => {
            let (away, open, count) = app.read(|r, ctx| {
                let q = DecisionQuery { states: vec![DecisionState::Open], ..Default::default() };
                let list = crate::domain::ops::needs_you::list(r, ctx.cfg, ctx.now)?;
                // The asks Needs you stands in for (ready merges, folds, put off) aren't listed twice.
                let open: Vec<Decision> =
                    r.decisions(&q)?.into_iter().filter(|d| !list.hidden.contains(&d.id)).collect();
                Ok((cockpit::owner_away(r, ctx)?, open, list.count))
            })?;
            let mut lines = vec![format!(
                "{count} waiting on you{}",
                if away { " · you are away: questions wait here first" } else { "" }
            )];
            lines.extend(open.iter().map(|d| {
                let opts = if d.options.is_empty() { String::new() } else { format!(" [{}]", d.options.join(" / ")) };
                format!("{}  {}{opts}", d.id, d.what)
            }));
            if !open.is_empty() {
                lines.push("next: `loom decide answer D-n \"<answer>\"` or the board's Now page".into());
            }
            Out::new(&serde_json::json!({"away": away, "open": open, "count": count}), lines.join("\n"))
        }
    }
}
