//! Reservations (CER-200): shared numbers handed out once. On 2026-11-06 two PRs in two sessions took migration
//! 00179 and nothing warned until the council compared them after the fact; dev-server ports went by chat.
//! `loom reserve migration <repo>` returns the next number above everything on release, main, every open PR, the
//! PRs merged since the clone last fetched, and every live reservation, and holds it for the caller's branch until that branch's PR merges or closes.

use serde::{Deserialize, Serialize};

use super::Ctx;
use super::council::migration_number;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::gh::gate::glob_match;
use crate::store::{HoldQuery, PrQuery, Tx};

/// A migration number already used somewhere, and where.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Taken {
    pub number: u64,
    pub path: String,
    /// `origin/release`, `app#504`, `H-3 (Kaze)`.
    pub source: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Reserved {
    pub hold: Hold,
    pub number: u64,
    /// The number as the repo writes it: `V141`, `000180`.
    pub file_prefix: String,
    /// The highest number taken before it, and where.
    pub above: Option<Taken>,
    /// Every place a number was read from.
    pub sources: Vec<String>,
    /// The caller already held this one for the branch.
    pub again: bool,
}

/// The migration files among `paths`: `[domain.schema] paths` with a numbered name.
pub fn migrations<'a>(cfg: &crate::config::Config, paths: impl IntoIterator<Item = &'a String>) -> Vec<(u64, String)> {
    let globs = cfg.domain.get("schema").map(|d| d.paths.clone()).unwrap_or_default();
    paths
        .into_iter()
        .filter(|p| globs.iter().any(|g| glob_match(g, p)))
        .filter_map(|p| migration_number(p).map(|n| (n, p.clone())))
        .collect()
}

/// `V141` for a repo whose files are Flyway's, `000180` for one that pads to six digits.
fn file_prefix(number: u64, taken: &[Taken]) -> String {
    let name = |t: &Taken| t.path.rsplit('/').next().unwrap_or(&t.path).to_string();
    let flyway = taken.iter().filter(|t| name(t).starts_with('V')).count() * 2 > taken.len();
    let width = taken
        .iter()
        .filter(|t| !name(t).starts_with('V'))
        .map(|t| name(t).chars().take_while(char::is_ascii_digit).count())
        .max()
        .unwrap_or(0);
    if flyway || taken.is_empty() { format!("V{number}") } else { format!("{number:0width$}") }
}

/// Reserves the next migration number in `repo` (its GitHub name) for `branch`. `in_git` is what the clone's
/// release and main branches hold, read by the caller.
pub fn migration(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    repo: &str,
    branch: Option<&str>,
    in_git: Vec<Taken>,
    sources: Vec<String>,
    another: bool,
) -> Result<Reserved> {
    let session = ctx.session_id.clone();
    let q = HoldQuery { kinds: vec![HoldKind::Migration], repo: Some(repo.to_string()), ..Default::default() };
    let holds = super::hold::live(&*tx, ctx.now, &q)?;
    let mut taken = in_git;
    let mut sources = sources;
    let states = vec![PrState::Open, PrState::Draft, PrState::Merged];
    let prs = tx.prs(&PrQuery { states, ..Default::default() })?;
    for pr in prs.iter().filter(|p| super::hold::repo_is(&p.repo, repo)) {
        let label = match pr.state {
            PrState::Merged => format!("{} (merged)", super::proof::label(ctx.cfg, pr)),
            _ => super::proof::label(ctx.cfg, pr),
        };
        for (number, path) in migrations(ctx.cfg, &pr.detail.files) {
            taken.push(Taken { number, path, source: label.clone() });
        }
        sources.push(label);
    }
    let mut held = Vec::new();
    for h in &holds {
        let Ok(number) = h.value.parse::<u64>() else { continue };
        let who = super::hold::holder(&*tx, h)?.unwrap_or_else(|| "the owner".into());
        let path = h.label.clone().unwrap_or_else(|| h.value.clone());
        held.push(Taken { number, path, source: format!("{} ({who})", h.id) });
        if !another && h.session_id == session && h.branch.as_deref() == branch {
            let file_prefix = h.label.clone().unwrap_or_else(|| h.value.clone());
            return Ok(Reserved { hold: h.clone(), number, file_prefix, above: None, sources, again: true });
        }
    }
    let files = taken.clone();
    taken.extend(held);
    let above = taken.iter().max_by_key(|t| t.number).cloned();
    let number = above.as_ref().map_or(1, |t| t.number + 1);
    let file_prefix = file_prefix(number, &files);
    let hold = super::hold::set(
        tx,
        ctx,
        &Hold {
            id: String::new(),
            kind: HoldKind::Migration,
            repo: Some(repo.to_string()),
            value: number.to_string(),
            label: Some(file_prefix.clone()),
            session_id: session,
            run_id: None,
            work_id: None,
            branch: branch.map(str::to_string),
            host: None,
            held_at: ctx.now,
            released_at: None,
            released_why: None,
        },
    )?;
    Ok(Reserved { hold, number, file_prefix, above, sources, again: false })
}

/// Reserves the first port of `[coord] ports` that no live reservation holds and `free` says nothing listens on.
pub fn port(tx: &mut dyn Tx, ctx: &Ctx, what: Option<&str>, host: &str, free: &dyn Fn(u16) -> bool) -> Result<Hold> {
    let (first, last) = ctx.cfg.coord.port_range()?;
    let held: Vec<u16> =
        super::hold::live(&*tx, ctx.now, &HoldQuery { kinds: vec![HoldKind::Port], ..Default::default() })?
            .iter()
            .filter_map(|h| h.value.parse().ok())
            .collect();
    let port = (first..=last).find(|p| !held.contains(p) && free(*p)).ok_or_else(|| {
        Error::refused(format!("every port in {first}-{last} is reserved or in use (`loom reserve list`)"))
    })?;
    super::hold::set(
        tx,
        ctx,
        &Hold {
            id: String::new(),
            kind: HoldKind::Port,
            repo: None,
            value: port.to_string(),
            label: what.map(str::to_string),
            session_id: ctx.session_id.clone(),
            run_id: None,
            work_id: None,
            branch: None,
            host: Some(host.to_string()),
            held_at: ctx.now,
            released_at: None,
            released_why: None,
        },
    )
}

/// Registers a long-lived process (a dev server, OrbStack for a test run) under the caller's session.
pub fn process(tx: &mut dyn Tx, ctx: &Ctx, pid: u32, name: &str, work: Option<&str>, host: &str) -> Result<Hold> {
    let q = HoldQuery { kinds: vec![HoldKind::Process], ..Default::default() };
    if let Some(h) = tx.holds(&q)?.into_iter().find(|h| h.value == pid.to_string() && h.host.as_deref() == Some(host)) {
        if h.session_id == ctx.session_id || ctx.is_human() {
            return Ok(h);
        }
        let who = super::hold::holder(&*tx, &h)?.unwrap_or_default();
        return Err(Error::refused(format!("pid {pid} is already {who}'s ({})", h.id)));
    }
    let work = work.map(|w| super::need_work(&*tx, w)).transpose()?.map(|w| w.id);
    super::hold::set(
        tx,
        ctx,
        &Hold {
            id: String::new(),
            kind: HoldKind::Process,
            repo: None,
            value: pid.to_string(),
            label: Some(name.to_string()),
            session_id: ctx.session_id.clone(),
            run_id: None,
            work_id: work,
            branch: None,
            host: Some(host.to_string()),
            held_at: ctx.now,
            released_at: None,
            released_why: None,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(n: u64, path: &str) -> Taken {
        Taken { number: n, path: path.into(), source: "x".into() }
    }

    #[test]
    fn the_repo_style_of_number() {
        assert_eq!(file_prefix(141, &[t(140, "src/main/resources/db/migration/V140__x.sql")]), "V141");
        assert_eq!(file_prefix(180, &[t(179, "migrations/000179_ds.up.sql")]), "000180");
        assert_eq!(file_prefix(43, &[t(42, "migrations/0042_ds.sql")]), "0043");
        assert_eq!(file_prefix(1, &[]), "V1");
    }
}
