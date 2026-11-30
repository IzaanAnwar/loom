//! CER-646: a card's full story on the hub: its labels and size, the comments people leave on it, the links between
//! cards (blocks, blocked by, relates to) shown on both, and a history of everything that happened to it, from the
//! hub's own record and from the facts laptops send (stages, PRs, reviews, CI on a PR head, prod releases).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::board::ITEM_STAGE;
use super::cards::{self, Card, Column, HistoryEntry, PR_CI, PR_CLOSED, PR_OPENED, PR_REVIEWED, RELEASE_PROD};
use super::insights::PR_MERGED;
use super::model::*;
use crate::clock::Ts;
use crate::domain::model::Stage;
use crate::error::{Error, Result};
use crate::store::hub::HubStore;

/// The sizes a card's estimate is one of.
pub const SIZES: [&str; 5] = ["xs", "s", "m", "l", "xl"];
const LABELS_MAX: usize = 10;
const LABEL_MAX: usize = 32;
const COMMENT_MAX: usize = 4_000;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CommentView {
    pub id: String,
    pub by: String,
    pub at: Ts,
    pub edited_at: Option<Ts>,
    /// Markdown; the board renders it through the server's sanitiser.
    pub body: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    Blocks,
    BlockedBy,
    Relates,
}

impl LinkKind {
    fn words(self) -> &'static str {
        match self {
            LinkKind::Blocks => "blocks",
            LinkKind::BlockedBy => "blocked by",
            LinkKind::Relates => "relates to",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkView {
    pub kind: LinkKind,
    pub card: String,
    pub title: String,
    /// The other card is shipped or closed: a block by it no longer holds.
    pub done: bool,
}

/// Labels as the hub keeps them: trimmed, lowercase, one space between words, each once, sorted.
pub fn check_labels(labels: &[String]) -> Result<Vec<String>> {
    let mut out = BTreeSet::new();
    for l in labels {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if l.is_empty() {
            continue;
        }
        let ok = l.chars().count() <= LABEL_MAX && l.chars().all(|c| c.is_alphanumeric() || " -_./".contains(c));
        if !ok {
            return Err(Error::usage(format!(
                "{:?} is no label: up to {LABEL_MAX} letters, digits, spaces, `-`, `_`, `.` or `/`",
                l.chars().take(LABEL_MAX + 8).collect::<String>()
            )));
        }
        out.insert(l);
    }
    if out.len() > LABELS_MAX {
        return Err(Error::usage(format!("a card has at most {LABELS_MAX} labels")));
    }
    Ok(out.into_iter().collect())
}

pub fn check_estimate(e: &str) -> Result<String> {
    let e = e.trim().to_lowercase();
    SIZES
        .contains(&e.as_str())
        .then_some(e)
        .ok_or_else(|| Error::usage(format!("a size is one of {}", SIZES.join(", "))))
}

/// Labels, comments and links for every card, read once per board.
pub(super) struct Story {
    labels: BTreeMap<String, Vec<String>>,
    links: Vec<CardLinkRow>,
    titles: BTreeMap<String, (String, bool)>,
}

impl Story {
    pub(super) fn read(db: &dyn HubStore, outcomes: &[Outcome]) -> Result<Story> {
        let mut labels: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (card, label) in db.card_labels()? {
            labels.entry(card).or_default().push(label);
        }
        let links = db.card_links()?;
        let mut titles: BTreeMap<String, (String, bool)> =
            outcomes.iter().map(|o| (o.id.clone(), (o.title.clone(), o.closed_at.is_some()))).collect();
        // A linked card off the board (closed long ago) still has its title.
        for id in links.iter().flat_map(|l| [&l.from_id, &l.to_id]) {
            if !titles.contains_key(id)
                && let Some(o) = db.outcome(id)?
            {
                titles.insert(o.id.clone(), (o.title, o.closed_at.is_some()));
            }
        }
        Ok(Story { labels, links, titles })
    }

    pub(super) fn labels(&self, id: &str) -> Vec<String> {
        self.labels.get(id).cloned().unwrap_or_default()
    }

    /// A card's links from its side, with whether the other card is done (`columns` holds the board's columns).
    pub(super) fn links(&self, id: &str, columns: &BTreeMap<String, Column>) -> Vec<LinkView> {
        let done = |c: &str| {
            columns.get(c).map(|col| *col == Column::Shipped).unwrap_or(false)
                || self.titles.get(c).is_some_and(|(_, closed)| *closed)
        };
        self.links
            .iter()
            .filter_map(|l| {
                let (kind, other) = match (l.kind.as_str(), l.from_id == id, l.to_id == id) {
                    ("blocks", true, _) => (LinkKind::Blocks, &l.to_id),
                    ("blocks", _, true) => (LinkKind::BlockedBy, &l.from_id),
                    (_, true, _) => (LinkKind::Relates, &l.to_id),
                    (_, _, true) => (LinkKind::Relates, &l.from_id),
                    _ => return None,
                };
                Some(LinkView {
                    kind,
                    card: other.clone(),
                    title: self.titles.get(other).map(|(t, _)| t.clone()).unwrap_or_default(),
                    done: done(other),
                })
            })
            .collect()
    }
}

/// The comments people can read: every one not deleted, oldest first.
pub(super) fn comments(db: &dyn HubStore, id: &str) -> Result<Vec<CommentView>> {
    Ok(db
        .card_comments(id)?
        .into_iter()
        .filter(|c| c.deleted_at.is_none())
        .map(|c| CommentView { id: c.id, by: c.by, at: c.at, edited_at: c.edited_at, body: c.body })
        .collect())
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

/// `acme-app#12` for a PR link, else the link itself.
fn pr_name(url: &str, repo: Option<&str>) -> String {
    let number = url.rsplit('/').next().filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    match (repo, number) {
        (Some(r), Some(n)) => format!("{r}#{n}"),
        (None, Some(n)) => format!("PR #{n}"),
        _ => url.to_string(),
    }
}

fn entry(at: Ts, kind: &str, by: Option<&str>, text: String, link: Option<&str>) -> HistoryEntry {
    HistoryEntry { at, kind: kind.into(), by: by.map(str::to_string), text, link: link.map(str::to_string) }
}

/// What the laptops' facts add to a card's history: stage moves (whose laptop said so), PRs opened, reviewed,
/// merged and closed, CI on a PR head, and the prod releases of its repos after a part of it merged.
pub(super) fn fact_history(id: &str, facts: &[&Fact], releases: &[Fact], closed: Option<Ts>) -> Vec<HistoryEntry> {
    let mut out = Vec::new();
    let mut merged_in: BTreeMap<String, Ts> = BTreeMap::new();
    for f in facts {
        let by = Some(f.person_id.as_str());
        // A module's facts show on its feature with the module named.
        let on = f.outcome_id.as_deref().filter(|o| *o != id).map(|o| format!("{o}: ")).unwrap_or_default();
        let pr = s(&f.data, "pr");
        let name = pr.map(|u| pr_name(u, f.repo.as_deref())).unwrap_or_default();
        match f.kind.as_str() {
            ITEM_STAGE => {
                let (Some(work), Some(stage)) = (&f.work_id, s(&f.data, "stage").and_then(|x| x.parse::<Stage>().ok()))
                else {
                    continue;
                };
                if stage >= Stage::Merged
                    && stage != Stage::Cancelled
                    && let Some(r) = &f.repo
                {
                    let t = merged_in.entry(r.clone()).or_insert(f.at);
                    *t = (*t).min(f.at);
                }
                out.push(entry(f.at, "stage", by, format!("{on}{work} {}", stage.words()), None));
            }
            PR_OPENED if pr.is_some() => out.push(entry(f.at, "pr", by, format!("{on}opened {name}"), pr)),
            PR_MERGED if pr.is_some() => {
                if let Some(r) = &f.repo {
                    let t = merged_in.entry(r.clone()).or_insert(f.at);
                    *t = (*t).min(f.at);
                }
                let rounds = f.data.get("review_rounds").and_then(Value::as_u64).unwrap_or(0);
                let after = match rounds {
                    0 => String::new(),
                    1 => " after 1 review round".into(),
                    n => format!(" after {n} review rounds"),
                };
                out.push(entry(f.at, "pr", by, format!("{on}merged {name}{after}"), pr));
            }
            PR_CLOSED if pr.is_some() => out.push(entry(f.at, "pr", by, format!("{on}closed {name} without merging"), pr)),
            PR_REVIEWED if pr.is_some() => {
                // Whose laptop saw it, not who reviewed: the text names only the PR and the review's state.
                let what = match s(&f.data, "state").unwrap_or("") {
                    "approved" => "approved",
                    "changes_requested" => "changes requested",
                    _ => "comments",
                };
                out.push(entry(f.at, "review", by, format!("{on}review on {name}: {what}"), pr));
            }
            PR_CI if pr.is_some() => {
                let head = s(&f.data, "head_sha").map(|h| format!(" at {}", h.chars().take(7).collect::<String>()));
                let what = if s(&f.data, "state") == Some("passing") { "passed" } else { "failed" };
                out.push(entry(f.at, "ci", by, format!("{on}CI {what} on {name}{}", head.unwrap_or_default()), pr));
            }
            _ => {}
        }
    }
    for r in releases.iter().filter(|r| r.kind == RELEASE_PROD) {
        let Some(repo) = &r.repo else { continue };
        let after_merge = merged_in.get(repo).is_some_and(|t| r.at >= *t);
        if after_merge && closed.is_none_or(|c| r.at <= c) {
            let tag = s(&r.data, "tag").map(|t| format!(" {t}")).unwrap_or_default();
            out.push(entry(r.at, "release", Some(&r.person_id), format!("released {repo}{tag} to prod"), None));
        }
    }
    out
}

// ---- writes

fn check_comment(body: &str) -> Result<String> {
    let body = body.trim();
    if body.is_empty() || body.chars().count() > COMMENT_MAX {
        return Err(Error::usage(format!("a comment is 1 to {COMMENT_MAX} characters")));
    }
    if let Some(c) = crate::domain::mask::credential_in(body) {
        return Err(Error::refused(format!("the comment looks like it carries a credential ({c})")));
    }
    Ok(body.to_string())
}

fn need_card(db: &dyn HubStore, id: &str) -> Result<Outcome> {
    db.outcome(id)?.ok_or_else(|| Error::usage(format!("no card {id}")))
}

fn event(db: &dyn HubStore, card: &str, at: Ts, by: &str, kind: &str, text: String) -> Result<()> {
    db.add_card_event(&CardEvent { card_id: card.into(), at, by: Some(by.into()), kind: kind.into(), text })
}

pub fn comment(db: &dyn HubStore, by: &str, id: &str, body: &str, now: Ts) -> Result<Card> {
    need_card(db, id)?;
    let body = check_comment(body)?;
    let c = CardComment {
        id: format!("CC-{}", crate::domain::ops::new_id(now)),
        card_id: id.into(),
        by: by.into(),
        at: now,
        body,
        edited_at: None,
        deleted_at: None,
    };
    db.add_card_comment(&c)?;
    event(db, id, now, by, "comment", "commented".into())?;
    cards::card(db, id, now)
}

/// The comment `cid` on card `id`, when `by` wrote it and it is still there.
fn own_comment(db: &dyn HubStore, by: &str, id: &str, cid: &str) -> Result<CardComment> {
    let c = db
        .card_comment(cid)?
        .filter(|c| c.card_id == id && c.deleted_at.is_none())
        .ok_or_else(|| Error::usage(format!("no comment {cid} on {id}")))?;
    if c.by != by {
        return Err(Error::refused("only its author edits or deletes a comment"));
    }
    Ok(c)
}

pub fn edit_comment(db: &dyn HubStore, by: &str, id: &str, cid: &str, body: &str, now: Ts) -> Result<Card> {
    let c = own_comment(db, by, id, cid)?;
    let body = check_comment(body)?;
    if body != c.body {
        db.edit_card_comment(cid, &body, now)?;
        event(db, id, now, by, "comment", "edited a comment".into())?;
    }
    cards::card(db, id, now)
}

pub fn delete_comment(db: &dyn HubStore, by: &str, id: &str, cid: &str, now: Ts) -> Result<Card> {
    own_comment(db, by, id, cid)?;
    db.delete_card_comment(cid, now)?;
    event(db, id, now, by, "comment", "deleted a comment".into())?;
    cards::card(db, id, now)
}

/// Links card `id` to `other`: it blocks it, is blocked by it, or they relate. One link per pair of cards.
pub fn link(db: &dyn HubStore, by: &str, id: &str, kind: LinkKind, other: &str, now: Ts) -> Result<Card> {
    need_card(db, id)?;
    let other = other.trim();
    if other == id {
        return Err(Error::usage("a card can't link to itself"));
    }
    need_card(db, other)?;
    if db.card_links()?.iter().any(|l| (l.from_id == id && l.to_id == other) || (l.from_id == other && l.to_id == id)) {
        return Err(Error::usage(format!("{id} and {other} are already linked: remove that link first")));
    }
    let (from, to, stored) = match kind {
        LinkKind::Blocks => (id, other, "blocks"),
        LinkKind::BlockedBy => (other, id, "blocks"),
        LinkKind::Relates => (id, other, "relates"),
    };
    db.add_card_link(&CardLinkRow { from_id: from.into(), to_id: to.into(), kind: stored.into(), by: by.into(), at: now })?;
    let back = match kind {
        LinkKind::Blocks => LinkKind::BlockedBy,
        LinkKind::BlockedBy => LinkKind::Blocks,
        LinkKind::Relates => LinkKind::Relates,
    };
    event(db, id, now, by, "link", format!("linked: {} {other}", kind.words()))?;
    event(db, other, now, by, "link", format!("linked: {} {id}", back.words()))?;
    cards::card(db, id, now)
}

pub fn unlink(db: &dyn HubStore, by: &str, id: &str, other: &str, now: Ts) -> Result<Card> {
    need_card(db, id)?;
    if !db.drop_card_link(id, other)? {
        return Err(Error::usage(format!("{id} has no link to {other}")));
    }
    event(db, id, now, by, "link", format!("removed the link to {other}"))?;
    event(db, other, now, by, "link", format!("removed the link to {id}"))?;
    cards::card(db, id, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_kept_lowercase_once_and_sorted() {
        let got = check_labels(&["  Billing ".into(), "billing".into(), "Tech  debt".into(), "".into()]).unwrap();
        assert_eq!(got, vec!["billing".to_string(), "tech debt".to_string()]);
        assert!(check_labels(&["<script>".into()]).is_err());
        assert!(check_labels(&(0..11).map(|n| format!("l{n}")).collect::<Vec<_>>()).is_err());
    }

    #[test]
    fn a_size_is_one_of_five() {
        assert_eq!(check_estimate(" M ").unwrap(), "m");
        assert!(check_estimate("huge").is_err());
    }

    #[test]
    fn a_pr_reads_as_repo_and_number() {
        assert_eq!(pr_name("https://github.com/acme/acme-app/pull/12", Some("acme-app")), "acme-app#12");
        assert_eq!(pr_name("https://github.com/acme/acme-app/pull/12", None), "PR #12");
    }
}
