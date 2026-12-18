//! The waiter's own pushes of a PR's branch: what tells a head it pushed from someone else's move. GitHub shows a
//! push a few seconds after git reports it, so right after a push it can still name the commit the push moved from.

use serde_json::Value;

use crate::clock::Ts;
use crate::domain::event::ty;
use crate::domain::model::Pr;
use crate::error::Result;
use crate::store::{EventQuery, Reader};

/// One move of the PR's branch by the waiter's session, as git named it (short shas).
pub(super) struct Move {
    pub from: String,
    pub to: String,
    pub at: Ts,
}

/// The session's recorded moves of `p`'s branch in `p`'s repository, oldest first.
pub(super) fn moves(r: &dyn Reader, session: Option<&str>, p: &Pr) -> Result<Vec<Move>> {
    let (Some(session), Some(branch)) = (session, p.branch.as_deref()) else { return Ok(Vec::new()) };
    let q = EventQuery { kinds: vec![ty::GIT_PUSH.into()], session_id: Some(session.into()), ..Default::default() };
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let mut out = Vec::new();
    for e in r.events(&q)? {
        if !text(&e.data, "repo").is_some_and(|repo| repo.eq_ignore_ascii_case(&p.repo)) {
            continue;
        }
        let moved = e.data.get("moves").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        for m in moved.iter().filter(|m| text(m, "branch").as_deref() == Some(branch)) {
            if let (Some(from), Some(to)) = (text(m, "from"), text(m, "to")) {
                out.push(Move { from, to, at: e.ts });
            }
        }
    }
    Ok(out)
}

/// Whether two shas name one commit: the shorter, of at least 7 hex digits, begins the longer.
pub(super) fn same(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    short.len() >= 7 && long.to_ascii_lowercase().starts_with(&short.to_ascii_lowercase())
}

/// The head a PR wait pins: GitHub's, unless the session's newest push of the branch moved it from GitHub's head
/// (GitHub has not shown that push yet), then the commit it pushed.
pub fn pinned_head(r: &dyn Reader, session: Option<&str>, p: &Pr) -> Result<Option<String>> {
    let Some(github) = p.head_sha.clone() else { return Ok(None) };
    let newest = moves(r, session, p)?.pop();
    Ok(Some(match newest {
        Some(m) if same(&github, &m.from) => m.to,
        _ => github,
    }))
}
