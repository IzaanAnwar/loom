//! What the stored vectors answer without a query: Related (rows near any row, on the item page and
//! `loom search related`) and the duplicate check on `work new`. Both read embeddings only, so Related works without
//! a keeper; the duplicate check needs the new item's vector from the keeper (the app or `loom serve`).

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use super::embed::{DIMS, normalise};
use super::engine::{Row, detail, item_row, names, row_key};
use super::model::DocRow;
use super::query::Parsed;
use crate::config::Config;
use crate::domain::item_key::ItemKeys;
use crate::error::Result;
use crate::store::search::{Exists, Scope, SearchDb};

/// Related shows at most this many rows.
pub const RELATED_MAX: usize = 5;
/// How far a chunk must stand above the row's own baseline (standard deviations of the cosines between the row's
/// mean vector and every chunk) to be related: the meaning leg's floor, calibrated on nonsense queries (LOOM-158 report).
pub const RELATED_FLOOR: f32 = super::engine::SEMANTIC_FLOOR;
/// The cosine between a new item's text and an existing item for "Possible duplicate". Calibrated on the live DB copy
/// (LOOM-158 report): the known pair ITEM-151/ITEM-150 is 0.915, the nearest item to any of 10 random items at most 0.844.
pub const DUPLICATE_AT: f32 = 0.88;
const POOL: usize = 300;

/// The row an id names: an item id is its item (an id `loom work rekey` moved, the item it moved to), `D-n`,
/// `MK-n`, `M-n` their docs, anything else a doc key.
pub fn row_of(db: &SearchDb, id: &str, cfg: &Config) -> Result<String> {
    Ok(if id.contains(':') {
        id.to_string()
    } else if id.starts_with("D-") {
        format!("decision:{id}")
    } else if id.starts_with("MK-") {
        format!("mistake:{id}")
    } else if id.starts_with("M-") {
        format!("msg:{id}")
    } else if ItemKeys::with(cfg, &db.item_keys()?).parse(id).is_some() {
        let now = db.exists(Exists::Work, id)?.map_or_else(|| id.to_string(), |(now, _)| now);
        format!("work:{now}")
    } else {
        id.to_string()
    })
}

/// The mean of a row's own doc's chunk vectors (an item's title and body, not its comments and evidence, which would
/// blur it), normalised; None when nothing of it is embedded yet.
pub fn row_vector(db: &SearchDb, key: &str) -> Result<Option<Vec<f32>>> {
    let Some(doc) = db.doc_by_key(key)? else { return Ok(None) };
    let docs = vec![doc.id];
    let vs = db.doc_vectors(&docs)?;
    if vs.is_empty() {
        return Ok(None);
    }
    let mut mean = vec![0f32; DIMS];
    for (_, v) in &vs {
        mean.iter_mut().zip(v).for_each(|(m, x)| *m += x);
    }
    normalise(&mut mean);
    Ok(Some(mean))
}

/// Rows near the row `key`, best first, above `floor`; never the row itself, and only what `scope` lets the reader
/// get (`engine::reader_scope`: an agent gets no room messages).
pub fn related(
    db: &SearchDb,
    cfg: &Config,
    key: &str,
    limit: usize,
    floor: Option<f32>,
    scope: &Scope,
) -> Result<Vec<Row>> {
    let Some(v) = row_vector(db, key)? else { return Ok(Vec::new()) };
    let (mut near, spread) = db.nearest_spread(&v, scope, POOL)?;
    let floor = floor.unwrap_or(RELATED_FLOOR);
    near.retain(|n| spread.z(n.cos) >= floor);
    let docs: HashMap<i64, DocRow> =
        db.docs(&near.iter().map(|n| n.doc_id).collect::<Vec<_>>())?.into_iter().map(|d| (d.id, d)).collect();
    let names = names(db, cfg)?;
    let blank = Parsed::default();
    let mut seen: HashSet<String> = HashSet::from([key.to_string()]);
    let mut out = Vec::new();
    for n in near {
        let Some(d) = docs.get(&n.doc_id) else { continue };
        let rk = row_key(d);
        if !seen.insert(rk.clone()) {
            continue;
        }
        let mut row = detail(db, &names, &blank, d, Some(n.chunk_id), "similar", n.cos as f64)?;
        if rk.starts_with("work:") && row.kind != super::model::Kind::Item {
            item_row(db, &mut row, &rk)?;
        }
        out.push(row);
        if out.len() >= limit {
            break;
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize)]
pub struct Duplicate {
    pub id: String,
    pub title: String,
    pub state: Option<String>,
    pub repo: Option<String>,
    pub cos: f32,
}

/// The text a new item is compared as: the same header and body an indexed item's first chunk is embedded with.
pub fn item_text(id: &str, title: &str, body: &str) -> String {
    let body: String = body.chars().take(super::text::CHUNK_TARGET).collect();
    format!("{id} {title} · item:\n{body}")
}

/// Existing items whose own text (not their comments) is at least `at` from the new item's vector.
pub fn duplicates(db: &SearchDb, v: &[f32], except: &str, at: Option<f32>) -> Result<Vec<Duplicate>> {
    let scope = Scope { kinds: vec!["item".into()], ..Default::default() };
    let near = db.nearest(v, &scope, 20, at.unwrap_or(DUPLICATE_AT))?;
    let docs: HashMap<i64, DocRow> =
        db.docs(&near.iter().map(|n| n.doc_id).collect::<Vec<_>>())?.into_iter().map(|d| (d.id, d)).collect();
    let mut out: Vec<Duplicate> = Vec::new();
    for n in near {
        let Some(d) = docs.get(&n.doc_id) else { continue };
        let Some(w) = d.work_id.clone() else { continue };
        if w == except || out.iter().any(|x| x.id == w) {
            continue;
        }
        let state = db.live(std::slice::from_ref(&w), &[], &[])?.remove(&w).and_then(|l| l.state);
        let title = d.title.strip_prefix(&format!("{w} ")).unwrap_or(&d.title).to_string();
        out.push(Duplicate { id: w, title, state, repo: d.repo.clone(), cos: (n.cos * 1000.0).round() / 1000.0 });
    }
    out.truncate(3);
    Ok(out)
}

pub fn render(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "Nothing related clears the floor (or nothing of it is embedded yet).".into();
    }
    rows.iter()
        .map(|r| {
            let state = r.state.as_deref().map(|s| format!("  [{s}]")).unwrap_or_default();
            format!(
                "{:<8} {}{state}\n         {} · {}\n         {}",
                r.kind.as_str(),
                r.title,
                r.place,
                r.snippet,
                r.target
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
