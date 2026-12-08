//! Closes the loop out to GitHub, so an issue never says open after its work shipped: a comment when the work
//! is done, a close when it is released. Only issues the owner linked (a human, or an agent under full access), only
//! through `gh` as the user running `loom serve`, and each step once.

use serde_json::json;

use crate::domain::event::ty;
use crate::domain::model::*;
use crate::domain::ops::{self, Ctx};
use crate::error::{Error, Result};
use crate::store::{EventQuery, Reader, Tx};

#[derive(Clone, Debug, PartialEq)]
pub struct Write {
    pub work_id: String,
    pub reference: String,
    pub url: String,
    /// `done` or `released`: what `issue_link.written` becomes.
    pub step: &'static str,
    pub close: bool,
    pub body: String,
}

/// The issue's URL on the GitHub this process talks to.
pub fn issue_url(reference: &str) -> Option<String> {
    issue_url_on(&super::host::web(), reference)
}

pub fn issue_url_on(web: &str, reference: &str) -> Option<String> {
    let (repo, n) = reference.split_once('#')?;
    let (owner, name) = repo.split_once('/')?;
    (super::is_slug(owner) && super::is_slug(name) && n.parse::<u64>().is_ok())
        .then(|| format!("{web}/{owner}/{name}/issues/{n}"))
}

/// Linked by the owner, or by an agent under full access on the owner's behalf.
fn owner_linked(r: &dyn Reader, link: &IssueLink) -> Result<bool> {
    if ops::actor_for(r, &link.linked_by)?.kind == ActorKind::Human {
        return Ok(true);
    }
    let linked = r.events(&EventQuery {
        kinds: vec![ty::ISSUE_LINKED.to_string()],
        work_id: Some(link.work_id.clone()),
        subject: Some(link.reference.clone()),
        newest_first: true,
        limit: Some(1),
        ..Default::default()
    })?;
    Ok(linked.first().is_some_and(|e| e.actor_id == link.linked_by && e.data.get("grant").is_some()))
}

/// The writes due now, oldest link first.
pub fn plan(r: &dyn Reader) -> Result<Vec<Write>> {
    let mut out = Vec::new();
    for link in r.issue_links(None)? {
        let Some(url) = issue_url(&link.reference) else { continue };
        if !owner_linked(r, &link)? {
            continue;
        }
        let Some(work) = r.work(&link.work_id)? else { continue };
        let (step, close, body) = match (&work.released_in, work.state, link.written.as_deref()) {
            (Some(rel), _, w) if w != Some("released") => {
                let tags = r
                    .release(rel)?
                    .map(|r| r.tags.iter().map(|(k, t)| format!("{k} {t}")).collect::<Vec<_>>().join(", "))
                    .unwrap_or_default();
                ("released", true, format!("Released in {rel} ({tags}): {} \"{}\" is in prod.", work.id, work.title))
            }
            (None, WorkState::Done, None) => (
                "done",
                false,
                format!("{} \"{}\" is done in loom: merged, deployed to QA and verified there.", work.id, work.title),
            ),
            _ => continue,
        };
        out.push(Write { work_id: work.id, reference: link.reference, url, step, close, body });
    }
    Ok(out)
}

/// One issue comment, or a close with the comment (a closed issue just gets the comment).
pub fn perform(w: &Write, deadline: std::time::Duration) -> std::result::Result<(), String> {
    let host = super::host::current();
    let target = super::host::Target::from_url(&w.url).ok_or_else(|| format!("not an issue URL: {}", w.url))?;
    if w.close && host.issue_open(&target, deadline)? {
        host.close_issue(&target, &w.body, deadline)
    } else {
        host.comment(&target, &w.body, deadline).map(|_| ())
    }
}

/// Records what `perform` did: the link's `written` step and an event either way.
pub fn record(tx: &mut dyn Tx, ctx: &Ctx, w: &Write, result: &std::result::Result<(), String>) -> Result<()> {
    let link = tx
        .issue_links(Some(&w.work_id))?
        .into_iter()
        .find(|l| l.reference == w.reference)
        .ok_or_else(|| Error::not_found("issue link", &w.reference))?;
    let ev = ctx.event(ty::ISSUE_WRITTEN).work(Some(&w.work_id)).subject(w.reference.clone());
    match result {
        Ok(()) => {
            tx.put_issue_link(&IssueLink { written: Some(w.step.to_string()), ..link })?;
            let ev = ev.outcome("ok").data(json!({"step": w.step, "closed": w.close})).dedupe(format!(
                "{}:{}:{}:{}",
                ty::ISSUE_WRITTEN,
                w.work_id,
                w.reference,
                w.step
            ));
            ops::emit(tx, ctx, ev)?;
        }
        Err(e) => {
            let ev = ctx
                .event(ty::ISSUE_WRITE_FAILED)
                .work(Some(&w.work_id))
                .subject(w.reference.clone())
                .outcome("fail")
                .data(json!({"step": w.step, "error": e}))
                .dedupe(format!("{}:{}:{}:{}:{}", ty::ISSUE_WRITE_FAILED, w.work_id, w.reference, w.step, clip(e)));
            ops::emit(tx, ctx, ev)?;
        }
    }
    Ok(())
}

fn clip(s: &str) -> &str {
    let mut end = s.len().min(80);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_urls_from_refs_only_when_safe() {
        assert_eq!(issue_url_on("https://github.com", "acme/acme-app#12").as_deref(), Some("https://github.com/acme/acme-app/issues/12"));
        assert_eq!(
            issue_url_on("https://github.acme.example", "acme/app#3").as_deref(),
            Some("https://github.acme.example/acme/app/issues/3")
        );
        assert_eq!(issue_url("a/b#x"), None);
        assert_eq!(issue_url("a\"/b#1"), None);
    }
}
