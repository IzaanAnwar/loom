//! `loom search eval <file>`: each case's expected keys and where they ranked, and the design's targets (ID jumps
//! at rank 1, bold keys as the Top hit, listed keys within their top k, MRR, nonsense with no rows).

use serde::{Deserialize, Serialize};

use super::engine::{self, Embed, Request, Results, Row};
use super::model::{Group, Kind};
use super::related;
use crate::clock::Ts;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::store::search::SearchDb;

#[derive(Debug, Deserialize)]
pub struct EvalFile {
    /// Rows of these items are left out of the scoring (the design names its own item).
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(default)]
    pub case: Vec<Case>,
    #[serde(default)]
    pub nonsense: Vec<Nonsense>,
    /// Item pairs `work new`'s duplicate check must flag: `new` made again as `of`.
    #[serde(default)]
    pub duplicate: Vec<DuplicatePair>,
    /// Items whose text the duplicate check must flag nothing for.
    #[serde(default)]
    pub distinct: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct DuplicatePair {
    pub new: String,
    pub of: String,
}

#[derive(Debug, Serialize)]
pub struct DupResult {
    pub new: String,
    pub want: Option<String>,
    pub flagged: Vec<(String, f32)>,
    /// The nearest other item, flagged or not: what the threshold is calibrated on.
    pub nearest: Option<(String, f32)>,
    pub ok: bool,
}

#[derive(Debug, Deserialize)]
pub struct Case {
    pub n: String,
    pub q: String,
    /// Must be the Top hit (`jump:` keys are ID jumps).
    pub top: Option<String>,
    #[serde(default)]
    pub not_top: Vec<String>,
    #[serde(default)]
    pub expect: Vec<Expect>,
    /// Chips the parse must show (`since`, `by`).
    #[serde(default)]
    pub chips: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Expect {
    /// items | sessions | prs | messages | docs | any
    pub group: String,
    pub keys: Vec<String>,
    pub k: usize,
}

#[derive(Debug, Deserialize)]
pub struct Nonsense {
    pub q: String,
}

#[derive(Debug, Serialize)]
pub struct KeyRank {
    pub key: String,
    pub group: String,
    pub rank: Option<usize>,
    pub k: usize,
    pub ok: bool,
}

#[derive(Debug, Serialize)]
pub struct CaseResult {
    pub n: String,
    pub q: String,
    pub top: Option<String>,
    pub top_key: Option<String>,
    pub top_ok: Option<bool>,
    pub top_rank: Option<usize>,
    pub jump: bool,
    pub not_top_ok: bool,
    pub chips_ok: bool,
    pub keys: Vec<KeyRank>,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub cases: Vec<CaseResult>,
    pub nonsense: Vec<(String, usize)>,
    /// The best z each nonsense query reaches: the floor is calibrated above these.
    pub nonsense_cos: Vec<(String, f32)>,
    /// The best z each case's query reaches.
    pub case_cos: Vec<(String, f32)>,
    pub duplicates: Vec<DupResult>,
    pub semantic: super::embed::Semantic,
    pub jumps: (usize, usize),
    pub tops: (usize, usize),
    pub listed: (usize, usize),
    pub mrr: f64,
    pub nonsense_rows: usize,
    pub targets: Targets,
}

#[derive(Debug, Serialize)]
pub struct Targets {
    pub jumps_100: bool,
    pub tops_16_of_20: bool,
    pub listed_85: bool,
    pub mrr_08: bool,
    pub nonsense_0: bool,
    pub duplicates_ok: bool,
}

/// What an expected key may say about a row: its id, `ITEM-n`, `D-n`, `M-n`, `MK-n`, `repo#n`, a sha's first 7,
/// `session:<id8>:L<line>`, `doc:<path suffix>`, `jump:<id>`; `a|b` is either.
fn matches(row: &Row, key: &str) -> bool {
    if key.contains('|') {
        return key.split('|').any(|k| matches(row, k));
    }
    if let Some(id) = key.strip_prefix("jump:") {
        return row.why == "id"
            && (row.refs.iter().any(|r| r.eq_ignore_ascii_case(id))
                || row.id.ends_with(id)
                || row.title.starts_with(id));
    }
    if let Some(rest) = key.strip_prefix("session:") {
        let Some((sid, line)) = rest.split_once(":L") else { return false };
        let mut parts = row.id.splitn(3, ':');
        let (kind, s, l) = (parts.next(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        return matches!(kind, Some("prompt") | Some("answer")) && s.starts_with(sid) && l == line;
    }
    if let Some(suffix) = key.strip_prefix("doc:") {
        // A Windows path ends `memory\x.md`; the eval names it `memory/x.md`.
        return row.kind == Kind::Doc
            && row.target.split('#').next().is_some_and(|p| p.replace('\\', "/").ends_with(suffix));
    }
    let id = row.id.split_once(':').map(|(_, r)| r).unwrap_or(&row.id);
    if id == key || row.id == key {
        return true;
    }
    match row.kind {
        Kind::Pr => row.title.split_whitespace().next().is_some_and(|t| t.eq_ignore_ascii_case(key)),
        Kind::Commit => row.title.split_whitespace().next().is_some_and(|t| key.starts_with(t) && t.len() >= 7),
        _ => false,
    }
}

fn group_of(name: &str) -> Option<Group> {
    match name {
        "items" => Some(Group::Items),
        "sessions" => Some(Group::Sessions),
        "prs" => Some(Group::Prs),
        "messages" => Some(Group::Messages),
        "docs" => Some(Group::Docs),
        _ => None,
    }
}

/// Leaves out the ignored items' rows, and the moments, answers and reports that name them: the conversation that
/// designed search quotes its own test queries ("tld scope"), so it would match them word for word.
fn scored(rows: &[Row], ignore: &[String]) -> Vec<Row> {
    let talk = |r: &Row| matches!(r.kind, Kind::Prompt | Kind::Answer | Kind::Report);
    rows.iter()
        .filter(|r| {
            !ignore.iter().any(|i| {
                (r.work_id.as_deref() == Some(i.as_str()) && r.id.starts_with("work:"))
                    || (talk(r) && r.refs.iter().any(|x| x == i))
            })
        })
        .cloned()
        .collect()
}

/// The best z (standard deviations above the query's mean cosine) `q`'s meaning reaches anywhere in the index.
fn best_cos(db: &SearchDb, cfg: &Config, embed: &Option<Embed>, q: &str, now: Ts) -> Result<Option<f32>> {
    let Some(e) = embed else { return Ok(None) };
    let names = engine::names(db, cfg)?;
    let p = super::query::parse(q, now, &names);
    if p.meaning.trim().is_empty() {
        return Ok(None);
    }
    let Ok(v) = (e.0)(&p.meaning) else { return Ok(None) };
    let (near, spread) = db.nearest_spread(&v, &Default::default(), 1)?;
    Ok(near.first().map(|n| (spread.z(n.cos) * 100.0).round() / 100.0))
}

fn duplicate_check(db: &SearchDb, e: &Embed, new: &str, want: Option<&str>) -> Result<Option<DupResult>> {
    let Some(w) = db.work_src(new)? else { return Ok(None) };
    let Ok(v) = (e.0)(&related::item_text(&w.id, &w.title, &w.body)) else { return Ok(None) };
    let flagged: Vec<(String, f32)> =
        related::duplicates(db, &v, new, None)?.into_iter().map(|d| (d.id, d.cos)).collect();
    let nearest = related::duplicates(db, &v, new, Some(-1.0))?.into_iter().next().map(|d| (d.id, d.cos));
    let ok = match want {
        Some(of) => flagged.iter().any(|(id, _)| id == of),
        None => flagged.is_empty(),
    };
    Ok(Some(DupResult { new: new.into(), want: want.map(str::to_string), flagged, nearest, ok }))
}

pub fn run(
    db: &SearchDb,
    cfg: &Config,
    file: &EvalFile,
    now: Ts,
    boosts: &[String],
    embed: Option<Embed>,
    floor: Option<f32>,
) -> Result<Report> {
    let (no, on): (Vec<String>, Vec<String>) = boosts.iter().cloned().partition(|b| b.starts_with("no-"));
    let no: Vec<String> = no.iter().map(|b| b.trim_start_matches("no-").to_string()).collect();
    let ask = |q: &str| -> Result<Results> {
        let req = Request {
            q: q.to_string(),
            limit: engine::MAX_ROWS,
            now: Some(now),
            boosts: on.clone(),
            no_boosts: no.clone(),
            embed: embed.clone(),
            floor,
            ..Default::default()
        };
        engine::search(db, cfg, &req)
    };
    let mut cases = Vec::new();
    let (mut jumps, mut tops, mut listed) = ((0, 0), (0, 0), (0, 0));
    let mut rr = 0.0;
    let mut rr_n = 0;
    for c in &file.case {
        let res = ask(&c.q)?;
        let rows = scored(&res.results, &file.ignore);
        let jump = c.top.as_deref().is_some_and(|t| t.starts_with("jump:"));
        let top_rank = c.top.as_ref().and_then(|t| rows.iter().position(|r| matches(r, t)).map(|p| p + 1));
        let top_ok = c.top.as_ref().map(|_| top_rank == Some(1));
        if let Some(ok) = top_ok {
            if jump {
                jumps.1 += 1;
                jumps.0 += usize::from(ok);
            } else {
                tops.1 += 1;
                tops.0 += usize::from(ok);
            }
            rr += top_rank.map(|r| 1.0 / r as f64).unwrap_or(0.0);
            rr_n += 1;
        }
        let raw_top = res.top.as_ref();
        let not_top_ok = !c.not_top.iter().any(|k| raw_top.is_some_and(|t| matches(t, k)));
        let mut keys = Vec::new();
        for e in &c.expect {
            let pool: Vec<Row> = match group_of(&e.group) {
                Some(g) => scored(
                    &res.groups.iter().find(|x| x.group == g).map(|x| x.rows.clone()).unwrap_or_default(),
                    &file.ignore,
                ),
                None => rows.clone(),
            };
            for k in &e.keys {
                let rank = pool.iter().position(|r| matches(r, k)).map(|p| p + 1);
                let ok = rank.is_some_and(|r| r <= e.k);
                listed.1 += 1;
                listed.0 += usize::from(ok);
                keys.push(KeyRank { key: k.clone(), group: e.group.clone(), rank, k: e.k, ok });
            }
        }
        let chips_ok = c.chips.iter().all(|want| res.parsed.chips.iter().any(|ch| ch.kind == want));
        cases.push(CaseResult {
            n: c.n.clone(),
            q: c.q.clone(),
            top: c.top.clone(),
            top_key: rows.first().map(|r| r.id.clone()),
            top_ok,
            top_rank,
            jump,
            not_top_ok,
            chips_ok,
            keys,
        });
    }
    let mut nonsense = Vec::new();
    let mut nonsense_cos = Vec::new();
    for n in &file.nonsense {
        nonsense.push((n.q.clone(), ask(&n.q)?.total));
        if let Some(c) = best_cos(db, cfg, &embed, &n.q, now)? {
            nonsense_cos.push((n.q.clone(), c));
        }
    }
    let mut case_cos = Vec::new();
    for c in &file.case {
        if let Some(x) = best_cos(db, cfg, &embed, &c.q, now)? {
            case_cos.push((c.q.clone(), x));
        }
    }
    let mut duplicates = Vec::new();
    if let Some(e) = &embed {
        for d in &file.duplicate {
            duplicates.extend(duplicate_check(db, e, &d.new, Some(&d.of))?);
        }
        for id in &file.distinct {
            duplicates.extend(duplicate_check(db, e, id, None)?);
        }
    }
    let semantic = match &embed {
        Some(e) => (e.0)("probe").err().unwrap_or(super::embed::Semantic::On),
        None => super::embed::Semantic::NoServe,
    };
    let nonsense_rows: usize = nonsense.iter().map(|(_, n)| n).sum();
    let mrr = if rr_n == 0 { 0.0 } else { rr / rr_n as f64 };
    let pct = |(a, b): (usize, usize)| if b == 0 { 1.0 } else { a as f64 / b as f64 };
    let targets = Targets {
        jumps_100: jumps.0 == jumps.1,
        tops_16_of_20: pct(tops) >= 0.8,
        listed_85: pct(listed) >= 0.85,
        mrr_08: mrr >= 0.8,
        nonsense_0: nonsense_rows == 0,
        duplicates_ok: duplicates.iter().all(|d| d.ok),
    };
    Ok(Report {
        cases,
        nonsense,
        nonsense_cos,
        case_cos,
        duplicates,
        semantic,
        jumps,
        tops,
        listed,
        mrr: (mrr * 1000.0).round() / 1000.0,
        nonsense_rows,
        targets,
    })
}

pub fn load(path: &std::path::Path) -> Result<EvalFile> {
    let text =
        std::fs::read_to_string(path).map_err(|e| Error::usage(format!("cannot read {}: {e}", path.display())))?;
    toml::from_str(&text).map_err(|e| Error::usage(format!("bad eval file {}: {e}", path.display())))
}

pub fn render(r: &Report) -> String {
    let mut out = String::new();
    for c in &r.cases {
        let mark = |ok: bool| if ok { "ok  " } else { "MISS" };
        let top = match (&c.top, c.top_ok) {
            (Some(t), Some(ok)) => {
                format!("{} top {t} (rank {})", mark(ok), c.top_rank.map(|r| r.to_string()).unwrap_or("-".into()))
            }
            _ => "     no top key".to_string(),
        };
        out.push_str(&format!("{:>3}  {:<45} {top}\n", c.n, c.q.chars().take(45).collect::<String>()));
        for k in &c.keys {
            out.push_str(&format!(
                "       {} {:<10} {:<40} rank {} (top {})\n",
                mark(k.ok),
                k.group,
                k.key,
                k.rank.map(|r| r.to_string()).unwrap_or("-".into()),
                k.k
            ));
        }
        if !c.not_top_ok {
            out.push_str("       MISS an ignored item is the Top hit\n");
        }
        if !c.chips_ok {
            out.push_str("       MISS the expected chips did not appear\n");
        }
    }
    for (q, n) in &r.nonsense {
        let cos =
            r.nonsense_cos.iter().find(|(x, _)| x == q).map(|(_, c)| format!(" (best z {c})")).unwrap_or_default();
        out.push_str(&format!("  N  {q:<45} {n} rows{cos}\n"));
    }
    if !r.case_cos.is_empty() {
        let mut c: Vec<f32> = r.case_cos.iter().map(|(_, c)| *c).collect();
        c.sort_by(|a, b| a.total_cmp(b));
        out.push_str(&format!("  cases' best z: min {} median {} max {}\n", c[0], c[c.len() / 2], c[c.len() - 1]));
    }
    for d in &r.duplicates {
        out.push_str(&format!(
            "  D  {} {:<12} want {:<10} flagged {:?} nearest {:?}\n",
            if d.ok { "ok  " } else { "MISS" },
            d.new,
            d.want.as_deref().unwrap_or("nothing"),
            d.flagged,
            d.nearest
        ));
    }
    out.push_str(&format!("\n{}\n", r.semantic.line()));
    let t = &r.targets;
    let yes = |b: bool| if b { "met" } else { "NOT met" };
    out.push_str(&format!(
        "\nID jumps at rank 1: {}/{} ({})\nTop hit: {}/{} ({}; target 16/20)\nListed keys within top k: {}/{} = {:.0}% ({}; target 85%)\nMRR: {:.3} ({}; target 0.8)\nNonsense rows: {} ({}; target 0)\n",
        r.jumps.0,
        r.jumps.1,
        yes(t.jumps_100),
        r.tops.0,
        r.tops.1,
        yes(t.tops_16_of_20),
        r.listed.0,
        r.listed.1,
        if r.listed.1 == 0 { 100.0 } else { 100.0 * r.listed.0 as f64 / r.listed.1 as f64 },
        yes(t.listed_85),
        r.mrr,
        yes(t.mrr_08),
        r.nonsense_rows,
        yes(t.nonsense_0)
    ));
    out
}

/// The eval key a row is expected as (what `matches` reads back): its item, decision, message or mistake id, a PR's
/// `repo#n`, a moment's `session:<id8>:L<line>`, a doc's `doc:<path>`.
pub fn key_for(row_id: &str, title: &str, target: &str, work_id: Option<&str>) -> Option<String> {
    let (kind, rest) = row_id.split_once(':')?;
    Some(match kind {
        "work" | "handoff" | "comment" | "evidence" => work_id.unwrap_or(rest).to_string(),
        "decision" | "msg" | "mistake" | "session" => rest.to_string(),
        "pr" => title.split_whitespace().next()?.to_string(),
        "commit" => rest.chars().take(7).collect(),
        "prompt" | "answer" => {
            let mut p = rest.splitn(2, ':');
            let (sid, line) = (p.next()?, p.next()?);
            format!("session:{}:L{line}", &sid[..sid.len().min(8)])
        }
        "report" => row_id.to_string(),
        "doc" => format!("doc:{}", target.split('#').next()?),
        _ => return None,
    })
}

/// Appends a case from the board's "this was the one" key: the query, and the row the owner says should be the Top
/// hit. The case is numbered after the file's last.
pub fn append_case(path: &std::path::Path, q: &str, key: &str, at: &str) -> Result<String> {
    use std::io::Write;
    let existing = std::fs::read_to_string(path).unwrap_or_default();
    let n = format!("m{}", existing.matches("[[case]]").count() + 1);
    let quote = |s: &str| toml::Value::String(s.to_string()).to_string();
    let block = format!(
        "\n# Marked on the board {at}: the right result for this query.\n[[case]]\nn = {}\nq = {}\ntop = {}\n",
        quote(&n),
        quote(q),
        quote(key)
    );
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|e| Error::usage(format!("cannot append to {}: {e}", path.display())))?;
    f.write_all(block.as_bytes())?;
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marked_row_becomes_a_case_the_harness_reads() {
        assert_eq!(
            key_for("work:ITEM-150", "ITEM-150 x", "/work/ITEM-150", Some("ITEM-150")).as_deref(),
            Some("ITEM-150")
        );
        assert_eq!(key_for("handoff:ITEM-9", "", "", Some("ITEM-9")).as_deref(), Some("ITEM-9"));
        assert_eq!(key_for("prompt:522a6d20-aaaa:494", "", "", None).as_deref(), Some("session:522a6d20:L494"));
        assert_eq!(key_for("doc:/a/b.md#top", "", "/a/b.md#top", None).as_deref(), Some("doc:/a/b.md"));
        let p = std::env::temp_dir().join(format!("loom-eval-append-{}.toml", std::process::id()));
        std::fs::write(&p, "ignore = []\n").unwrap();
        append_case(&p, "tld \"scope\"", "ITEM-192", "2026-11-07").unwrap();
        let f = load(&p).unwrap();
        assert_eq!((f.case[0].q.as_str(), f.case[0].top.as_deref()), ("tld \"scope\"", Some("ITEM-192")));
        let _ = std::fs::remove_file(&p);
    }
}
