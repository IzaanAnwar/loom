//! Comments on a work item: written, edited and deleted in loom; mirrored to GitHub only when asked, and then
//! by `loom serve` in the background, so a comment never waits on GitHub.

use serde_json::json;

use super::{Ctx, emit, need_work, new_id};
use crate::domain::event::ty;
use crate::domain::model::*;
use crate::error::{Error, Result};
use crate::store::{PrQuery, Reader, Tx};

/// Where a mirrored comment goes: the item's first linked issue, else its open PR, else its newest PR.
pub fn mirror_target(r: &dyn Reader, work: &Work) -> Result<Option<String>> {
    let mut links = r.issue_links(Some(&work.id))?;
    links.sort_by(|a, b| (a.linked_at, &a.reference).cmp(&(b.linked_at, &b.reference)));
    if let Some(l) = links.into_iter().next() {
        return Ok(Some(l.reference));
    }
    if work.ext_source == Some(ExtSource::Github)
        && let Some(r) = &work.ext_ref
    {
        return Ok(Some(r.clone()));
    }
    let mut prs = r.prs(&PrQuery { work_id: Some(work.id.clone()), ..Default::default() })?;
    prs.sort_by_key(|p| std::cmp::Reverse(p.opened_at));
    let open = prs.iter().find(|p| matches!(p.state, PrState::Open | PrState::Draft));
    Ok(open.or(prs.first()).map(|p| p.url.clone()))
}

pub fn add(tx: &mut dyn Tx, ctx: &Ctx, work_id: &str, body_md: &str, mirror: bool) -> Result<Comment> {
    let work = need_work(tx, work_id)?;
    if body_md.trim().is_empty() {
        return Err(Error::usage("an empty comment"));
    }
    let mirror = if mirror {
        let target = mirror_target(&*tx, &work)?.ok_or_else(|| {
            Error::usage(format!("{work_id} has no linked issue or PR to post to; link one or leave GitHub out"))
        })?;
        Some(Mirror { state: MirrorState::Pending, target, url: None, error: None })
    } else {
        None
    };
    let c = Comment {
        id: new_id(ctx.now),
        work_id: work_id.to_string(),
        actor_id: ctx.actor.id.clone(),
        body_md: body_md.to_string(),
        created_at: ctx.now,
        edited_at: None,
        deleted_at: None,
        mirror,
    };
    tx.insert_comment(&c)?;
    let excerpt: String = body_md.trim().chars().take(200).collect();
    // Review PR #106 r1 D-S5: the whole text, so item history is searchable from the log.
    let mut data = json!({"comment_id": c.id, "excerpt": excerpt, "body": body_md});
    if let Some(m) = &c.mirror {
        data["mirror_to"] = json!(m.target);
    }
    let mut ev = ctx.event(ty::WORK_COMMENTED).work(Some(work_id)).data(data);
    if ctx.notifies() {
        ev = ev.notify(None);
    }
    emit(tx, ctx, ev)?;
    Ok(c)
}

fn need_own(r: &dyn Reader, ctx: &Ctx, id: &str) -> Result<Comment> {
    let c = r.comment(id)?.filter(|c| c.deleted_at.is_none()).ok_or_else(|| Error::not_found("comment", id))?;
    if !ctx.is_human() && c.actor_id != ctx.actor.id {
        return Err(Error::refused(format!("comment {id} is {}'s; an agent edits only its own", c.actor_id)));
    }
    Ok(c)
}

/// Edits stay in loom: a copy already on GitHub keeps its first text.
pub fn edit(tx: &mut dyn Tx, ctx: &Ctx, id: &str, body_md: &str) -> Result<Comment> {
    if body_md.trim().is_empty() {
        return Err(Error::usage("an empty comment; delete it instead"));
    }
    let mut c = need_own(&*tx, ctx, id)?;
    if c.body_md == body_md {
        return Ok(c);
    }
    c.body_md = body_md.to_string();
    c.edited_at = Some(ctx.now);
    tx.update_comment(&c)?;
    let data = json!({"comment_id": id, "body": body_md});
    emit(tx, ctx, ctx.event(ty::COMMENT_EDITED).work(Some(&c.work_id)).subject(id).data(data))?;
    Ok(c)
}

/// Deletes in loom only; a pending mirror is never posted.
pub fn delete(tx: &mut dyn Tx, ctx: &Ctx, id: &str) -> Result<Comment> {
    let mut c = need_own(&*tx, ctx, id)?;
    c.deleted_at = Some(ctx.now);
    tx.update_comment(&c)?;
    emit(tx, ctx, ctx.event(ty::COMMENT_DELETED).work(Some(&c.work_id)).subject(id).data(json!({"comment_id": id})))?;
    Ok(c)
}

/// One comment `loom serve` posts to GitHub.
#[derive(Clone, Debug, PartialEq)]
pub struct MirrorJob {
    pub comment_id: String,
    pub work_id: String,
    pub target: String,
    pub body: String,
}

pub fn pending_mirrors(r: &dyn Reader) -> Result<Vec<MirrorJob>> {
    let mut out = Vec::new();
    for c in r.pending_mirrors()? {
        let Some(m) = &c.mirror else { continue };
        let by = super::actor_for(r, &c.actor_id)?;
        let who = by.name.unwrap_or(by.id);
        let body = format!("{}\n\n<sub>From loom ({}), by {who}</sub>", c.body_md.trim_end(), c.work_id);
        out.push(MirrorJob { comment_id: c.id.clone(), work_id: c.work_id.clone(), target: m.target.clone(), body });
    }
    Ok(out)
}

/// Records what posting did: the comment's mirror state and one event.
pub fn record_mirror(
    tx: &mut dyn Tx,
    ctx: &Ctx,
    job: &MirrorJob,
    result: &std::result::Result<String, String>,
) -> Result<()> {
    let Some(mut c) = tx.comment(&job.comment_id)? else { return Ok(()) };
    let Some(m) = c.mirror.as_mut().filter(|m| m.state == MirrorState::Pending) else { return Ok(()) };
    let ev = match result {
        Ok(url) => {
            m.state = MirrorState::Posted;
            m.url = (!url.is_empty()).then(|| url.clone());
            m.error = None;
            ctx.event(ty::COMMENT_MIRRORED).outcome("ok").data(json!({"comment_id": c.id, "url": m.url}))
        }
        Err(e) => {
            m.state = MirrorState::Failed;
            m.error = Some(e.chars().take(300).collect());
            ctx.event(ty::COMMENT_MIRROR_FAILED).outcome("fail").data(json!({"comment_id": c.id, "error": m.error}))
        }
    };
    let ev = ev.work(Some(&c.work_id)).subject(job.target.clone()).dedupe(format!("comment.mirror:{}", c.id));
    tx.update_comment(&c)?;
    emit(tx, ctx, ev)?;
    Ok(())
}
