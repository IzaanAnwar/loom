//! GitHub issues the owner links to work: loom shows their state and writes back to them when the work is done
//! or released (`gh::writeback`), so only a human may link one.

use serde_json::json;

use super::{Ctx, emit, need_work};
use crate::domain::event::ty;
use crate::domain::model::IssueLink;
use crate::error::{Error, Result};
use crate::store::Tx;

/// `owner/name#N` from that ref or an issue URL.
pub fn parse_ref(s: &str) -> Result<String> {
    let s = s.trim();
    let r = match s.strip_prefix("https://github.com/") {
        Some(rest) => {
            let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
            match parts.as_slice() {
                [owner, name, "issues", n] => format!("{owner}/{name}#{n}"),
                _ => String::new(),
            }
        }
        None => s.to_string(),
    };
    crate::gh::writeback::issue_url(&r)
        .map(|_| r)
        .ok_or_else(|| Error::usage(format!("not a GitHub issue (owner/name#N or its URL): {s}")))
}

pub fn link(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, issue: &str) -> Result<IssueLink> {
    let ctx = &ctx.as_owner(
        "only the owner links a GitHub issue to work (loom writes back to linked issues); ask with `loom decide ask`",
    )?;
    need_work(tx, work_id)?;
    let reference = parse_ref(issue)?;
    if let Some(l) = tx.issue_links(Some(work_id))?.into_iter().find(|l| l.reference == reference) {
        return Ok(l);
    }
    let l = IssueLink {
        work_id: work_id.to_string(),
        reference: reference.clone(),
        linked_by: ctx.actor.id.clone(),
        linked_at: ctx.now,
        written: None,
    };
    tx.put_issue_link(&l)?;
    emit(tx, ctx, ctx.event(ty::ISSUE_LINKED).work(Some(work_id)).subject(reference).data(json!({})))?;
    Ok(l)
}

pub fn unlink(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, issue: &str) -> Result<bool> {
    let ctx = &ctx.as_owner("only the owner unlinks a GitHub issue")?;
    let reference = parse_ref(issue)?;
    let gone = tx.delete_issue_link(work_id, &reference)?;
    if gone {
        emit(tx, ctx, ctx.event(ty::ISSUE_UNLINKED).work(Some(work_id)).subject(reference))?;
    }
    Ok(gone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refs_from_urls_and_refs() {
        assert_eq!(parse_ref("https://github.com/a/b/issues/3").unwrap(), "a/b#3");
        assert_eq!(parse_ref(" a/b#3 ").unwrap(), "a/b#3");
        assert!(parse_ref("https://github.com/a/b/pull/3").is_err());
        assert!(parse_ref("a b#3").is_err());
    }
}
