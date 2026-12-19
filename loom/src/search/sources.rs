//! loom's own rows as search docs: items with their handoff, comments and evidence, decisions, mistakes, PRs and
//! commits, room messages and sessions. Every text is masked line by line before it is indexed.

use std::collections::BTreeMap;

use serde_json::Value;

use super::model::{Kind, NewChunk, NewDoc};
use super::text;
use crate::config::Config;
use crate::domain::item_key::ItemKeys;
use crate::domain::mask::withhold_lines;
use crate::error::Result;
use crate::store::search::{SearchDb, WorkSrc};

/// Repo names as refs and filters: `acme-billing`, whatever a text calls it (`domains`, the key, the full name).
#[derive(Clone, Debug, Default)]
pub struct Repos {
    by_alias: BTreeMap<String, String>,
}

impl Repos {
    pub fn new(cfg: &Config) -> Repos {
        let mut by_alias = BTreeMap::new();
        for (key, name) in &cfg.gh.repos {
            let name = crate::gh::GhConfig::repo_name(name).to_ascii_lowercase();
            let short = cfg.gh.short_name(&name).to_string();
            for alias in [key.to_ascii_lowercase(), short, name.clone()] {
                by_alias.entry(alias).or_insert_with(|| name.clone());
            }
        }
        Repos { by_alias }
    }

    /// The repo's name for an alias, an `owner/name`, or None when it isn't one of the synced repos.
    pub fn name(&self, alias: &str) -> Option<String> {
        let a = alias.rsplit('/').next().unwrap_or(alias).to_ascii_lowercase();
        self.by_alias.get(&a).cloned()
    }

    pub fn aliases(&self) -> impl Iterator<Item = (&String, &String)> {
        self.by_alias.iter()
    }
}

/// What builds docs: the config, the repos and the keys item ids are read with.
pub struct Ctx<'a> {
    pub cfg: &'a Config,
    pub repos: Repos,
    pub keys: ItemKeys,
}

impl<'a> Ctx<'a> {
    pub fn new(cfg: &'a Config, keys: ItemKeys) -> Ctx<'a> {
        Ctx { cfg, repos: Repos::new(cfg), keys }
    }

    /// The text's refs, PR refs as `<repo name>#n`.
    pub fn refs(&self, text: &str) -> Vec<String> {
        text::refs(text, &self.keys)
            .into_iter()
            .map(|r| match r.split_once('#') {
                Some((repo, n)) => format!("{}#{n}", self.repos.name(repo).unwrap_or_else(|| repo.to_string())),
                None => r,
            })
            .collect()
    }
}

/// Masked chunks of `text`, stored with their byte ranges in the masked text (chunks overlap by a sentence; the
/// ranges put the whole text back together); one empty chunk when there is no text, so the title is still found.
pub fn stored_chunks(text: &str) -> Vec<NewChunk> {
    let masked = withhold_lines(text);
    let mut out: Vec<NewChunk> = text::chunks(&masked)
        .into_iter()
        .map(|(s, e)| NewChunk {
            body: masked[s..e].to_string(),
            keep: true,
            src_line: None,
            src_from: Some(s as i64),
            src_len: Some((e - s) as i64),
        })
        .collect();
    if out.is_empty() {
        out.push(NewChunk { body: String::new(), keep: true, src_line: None, src_from: None, src_len: None });
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn doc(
    ctx: &Ctx,
    key: String,
    kind: Kind,
    target: String,
    title: String,
    body: &str,
    work_id: Option<String>,
    actor: Option<String>,
    at: String,
) -> NewDoc {
    let title = withhold_lines(&title);
    let mut refs = ctx.refs(&format!("{title}\n{body}"));
    if let Some(w) = &work_id {
        refs.push(w.clone());
    }
    refs.sort();
    refs.dedup();
    NewDoc {
        key,
        kind,
        target,
        title,
        work_id,
        session_id: None,
        repo: None,
        actor_id: actor,
        at,
        chunks: stored_chunks(body),
        refs,
    }
}

fn item_title(w: &WorkSrc) -> String {
    format!("{} {}", w.label, w.title)
}

/// An item and its handoff, comments and evidence; the keys of its deleted comments.
pub fn work(db: &SearchDb, ctx: &Ctx, id: &str) -> Result<(Vec<NewDoc>, Vec<String>)> {
    let Some(w) = db.work_src(id)? else {
        return Ok((Vec::new(), vec![format!("work:{id}"), format!("handoff:{id}")]));
    };
    let repo = w.repo.as_deref().and_then(|r| ctx.repos.name(r));
    let title = item_title(&w);
    let mut docs = Vec::new();
    let mut item = doc(
        ctx,
        format!("work:{id}"),
        Kind::Item,
        format!("/work/{id}"),
        title.clone(),
        &w.body,
        Some(id.to_string()),
        w.actor.clone(),
        w.created_at.clone(),
    );
    item.repo = repo.clone();
    docs.push(item);
    let mut gone = Vec::new();
    match db.handoff_src(id)? {
        Some((body, actor, ts)) if !body.trim().is_empty() => {
            let mut d = doc(
                ctx,
                format!("handoff:{id}"),
                Kind::Handoff,
                format!("/work/{id}#handoff"),
                title.clone(),
                &body,
                Some(id.to_string()),
                Some(actor),
                ts,
            );
            d.repo = repo.clone();
            docs.push(d);
        }
        _ => gone.push(format!("handoff:{id}")),
    }
    let (comments, deleted) = db.comment_src(id)?;
    gone.extend(deleted.into_iter().map(|c| format!("comment:{c}")));
    for c in comments {
        let mut d = doc(
            ctx,
            format!("comment:{}", c.id),
            Kind::Comment,
            format!("/work/{id}#c-{}", c.id),
            title.clone(),
            &c.body,
            Some(id.to_string()),
            Some(c.actor),
            c.at,
        );
        d.repo = repo.clone();
        docs.push(d);
    }
    for e in db.evidence_src(id)? {
        let body = format!("{} {}\n{}", e.kind, e.reference.as_deref().unwrap_or(""), e.body);
        let mut d = doc(
            ctx,
            format!("evidence:{}", e.id),
            Kind::Evidence,
            format!("/work/{id}#e-{}", e.id),
            title.clone(),
            &body,
            Some(id.to_string()),
            Some(e.actor),
            e.at,
        );
        d.repo = repo.clone();
        docs.push(d);
    }
    Ok((docs, gone))
}

fn option_labels(options: &str) -> String {
    let v: Value = serde_json::from_str(options).unwrap_or(Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|o| o.as_str().map(str::to_string).or_else(|| o.get("label")?.as_str().map(str::to_string)))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default()
}

pub fn decision(db: &SearchDb, ctx: &Ctx, id: &str) -> Result<Option<NewDoc>> {
    let Some(d) = db.decision_src(id)? else { return Ok(None) };
    let body = format!(
        "{}\n{}\nUnblocks: {}\nOptions: {}\nAnswer: {}",
        d.what,
        d.ask,
        d.unblocks,
        option_labels(&d.options),
        d.answer.as_deref().unwrap_or("")
    );
    Ok(Some(doc(
        ctx,
        format!("decision:{id}"),
        Kind::Decision,
        format!("/decisions/{id}"),
        format!("{} {}", d.id, d.what),
        &body,
        d.work_id,
        Some(d.asked_by),
        d.at,
    )))
}

pub fn mistake(db: &SearchDb, ctx: &Ctx, id: &str) -> Result<Option<NewDoc>> {
    let Some(m) = db.mistake_src(id)? else { return Ok(None) };
    let mut body = format!("{} ({})\n{}", m.kind, m.provenance.replace('_', " "), m.error.as_deref().unwrap_or(""));
    for (prov, note) in &m.notes {
        let who = if prov == "agent_claim" { "agent's claim, unverified" } else { "note" };
        body.push_str(&format!("\n\n{who}: {note}"));
    }
    let mut d = doc(
        ctx,
        format!("mistake:{id}"),
        Kind::Mistake,
        format!("/mistakes?id={id}"),
        format!("{} {} {}", m.id, m.kind.replace('_', " "), m.tool.as_deref().unwrap_or("")).trim().to_string(),
        &body,
        m.work_id,
        None,
        m.at,
    );
    d.session_id = m.session_id;
    d.repo = m.repo.as_deref().and_then(|r| ctx.repos.name(r));
    Ok(Some(d))
}

fn pr_target(work_id: Option<&str>, url: &str) -> String {
    match work_id {
        Some(w) => format!("/work/{w}#pr"),
        None => url.to_string(),
    }
}

pub fn pr(db: &SearchDb, ctx: &Ctx, url: &str) -> Result<Option<NewDoc>> {
    let Some(p) = db.pr_src(url)? else { return Ok(None) };
    let repo = ctx.repos.name(&p.repo).unwrap_or_else(|| p.repo.rsplit('/').next().unwrap_or(&p.repo).to_string());
    let mut body = format!("{}\n{}", p.title.as_deref().unwrap_or(""), p.branch.as_deref().unwrap_or(""));
    for (kind, author, text) in &p.thread {
        let who = author.as_deref().unwrap_or("");
        body.push_str(&format!("\n\n{} {who}:\n{text}", kind.replace('_', " ")));
    }
    let mut d = doc(
        ctx,
        format!("pr:{url}"),
        Kind::Pr,
        pr_target(p.work_id.as_deref(), url),
        format!("{repo}#{} {}", p.number, p.title.as_deref().unwrap_or("")).trim().to_string(),
        &body,
        p.work_id.clone(),
        p.author,
        p.at,
    );
    d.refs.push(format!("{repo}#{}", p.number));
    d.refs.sort();
    d.refs.dedup();
    d.repo = Some(repo);
    Ok(Some(d))
}

pub fn commit(ctx: &Ctx, c: &crate::store::search::CommitSrc) -> NewDoc {
    let sha = c.sha.rsplit(':').next().unwrap_or(&c.sha);
    let repo = c.parent.split("github.com/").nth(1).and_then(|r| r.split('/').nth(1)).and_then(|r| ctx.repos.name(r));
    let mut d = doc(
        ctx,
        format!("commit:{sha}"),
        Kind::Commit,
        pr_target(c.work_id.as_deref(), &c.parent),
        format!("{} {}", &sha[..sha.len().min(7)], c.subject.lines().next().unwrap_or("")),
        &c.subject,
        c.work_id.clone(),
        None,
        c.at.clone(),
    );
    d.refs.push(sha.to_string());
    d.repo = repo;
    d
}

pub fn message(db: &SearchDb, ctx: &Ctx, seq: i64) -> Result<Option<NewDoc>> {
    let Some(e) = db.message_src(seq)? else { return Ok(None) };
    let data: Value = e.data.as_deref().and_then(|d| serde_json::from_str(d).ok()).unwrap_or(Value::Null);
    let s = |k: &str| data.get(k).and_then(Value::as_str).filter(|v| !v.is_empty());
    let from = s("from_handle").or(s("from_name")).unwrap_or(&e.actor_id).to_string();
    let to = s("to").unwrap_or("").to_string();
    let text = s("text").unwrap_or("");
    let id = format!("M-{seq}");
    let title = if to.is_empty() { format!("{id} {from}") } else { format!("{id} {from} → {to}") };
    let work_id = e.work_id.clone().or_else(|| s("work").map(str::to_string));
    let mut d = doc(
        ctx,
        format!("msg:{id}"),
        Kind::Message,
        format!("/room?m={id}"),
        title,
        text,
        work_id,
        Some(e.actor_id),
        e.ts,
    );
    d.session_id = e.session_id;
    d.refs.push(id);
    Ok(Some(d))
}

/// A session by its name, folder and the titles Claude Code gave it (`titles`, from its transcript).
pub fn session(db: &SearchDb, ctx: &Ctx, id: &str, titles: &[String]) -> Result<Option<NewDoc>> {
    let Some(s) = db.session_src(id)? else { return Ok(None) };
    let name = s.name.clone().unwrap_or_else(|| id[..id.len().min(8)].to_string());
    let body = format!("{}\n{}\n{}", name, s.cwd.as_deref().unwrap_or(""), titles.join("\n"));
    let mut d = doc(
        ctx,
        format!("session:{id}"),
        Kind::Session,
        format!("/sessions/{id}"),
        format!("{name} {}", &s.started_at[..s.started_at.len().min(10)]),
        &body,
        None,
        None,
        s.started_at,
    );
    d.session_id = Some(id.to_string());
    d.refs.push(id.to_string());
    Ok(Some(d))
}
