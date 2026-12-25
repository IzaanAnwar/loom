//! The index's embeddings (`search_chunk.emb`: 384 little-endian f32, L2-normalised; an empty blob for a chunk too
//! short to embed; NULL while waiting). Nearest chunks are an exact dot product over the rows that pass the filters.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter};

use super::{Scope, SearchDb, Shift, keep_counts, kept_counts, marks, scope_sql, shift_counts, stale_counts};
use crate::error::Result;
use crate::search::embed::{self, BLOB_LEN};

/// A chunk the meaning leg found.
#[derive(Clone, Copy, Debug)]
pub struct Near {
    pub chunk_id: i64,
    pub doc_id: i64,
    pub cos: f32,
}

/// How a query's cosines spread over the chunks in scope.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spread {
    pub mean: f32,
    pub sd: f32,
    pub n: usize,
}

impl Spread {
    /// How many standard deviations above this query's mean a cosine is.
    pub fn z(&self, cos: f32) -> f32 {
        if self.sd > 0.0 { (cos - self.mean) / self.sd } else { 0.0 }
    }
}

/// What the backfill embeds: a chunk with its doc's title and kind for the context header.
pub struct Pending {
    pub chunk_id: i64,
    pub doc_id: i64,
}

struct Least(Near);

impl PartialEq for Least {
    fn eq(&self, o: &Self) -> bool {
        self.0.cos == o.0.cos
    }
}
impl Eq for Least {}
impl PartialOrd for Least {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Least {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.cos.total_cmp(&self.0.cos)
    }
}

fn dot_blob(q: &[f32], b: &[u8]) -> f32 {
    b.as_chunks::<4>().0.iter().zip(q).map(|(c, x)| f32::from_le_bytes(*c) * x).sum()
}

impl SearchDb {
    /// (embedded, waiting) chunks.
    pub fn embed_counts(&self) -> Result<(i64, i64)> {
        if let Some(kept) = self.kept_counts()? {
            return Ok(kept);
        }
        Ok(counted(&self.conn)?)
    }

    /// Whether any chunk has a vector yet: with none, a query's vector would match nothing.
    pub fn has_embeddings(&self) -> Result<bool> {
        if let Some((embedded, _)) = self.kept_counts()? {
            return Ok(embedded > 0);
        }
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM search_chunk WHERE length(emb) = ?1)",
            [BLOB_LEN as i64],
            |r| r.get(0),
        )?)
    }

    fn kept_counts(&self) -> Result<Option<(i64, i64)>> {
        Ok(kept_counts(&self.conn)?)
    }

    /// Counts the chunks when none are kept (a new index, a model change, another version of loom); inside the write
    /// transaction, so no write can land between the count and its store. Every write after shifts them.
    pub fn keep_embed_counts(&mut self, recount: bool) -> Result<()> {
        if !recount && self.kept_counts()?.is_some() {
            return Ok(());
        }
        self.tx(|c| {
            let (e, w) = counted(c)?;
            keep_counts(c, e, w)
        })
    }

    /// Chunks waiting for a vector, newest first (fresh words are searchable soonest).
    pub fn pending_embed(&self, limit: usize) -> Result<Vec<Pending>> {
        let mut st =
            self.conn.prepare("SELECT id, doc_id FROM search_chunk WHERE emb IS NULL ORDER BY id DESC LIMIT ?")?;
        let rows = st.query_map([limit as i64], |r| Ok(Pending { chunk_id: r.get(0)?, doc_id: r.get(1)? }))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores vectors (an empty blob marks a chunk left out) in one short transaction; a chunk deleted meanwhile is
    /// skipped.
    pub fn set_embeddings(&mut self, rows: &[(i64, Vec<u8>)]) -> Result<()> {
        self.tx(|c| {
            let mut shift = Shift::default();
            for (id, blob) in rows {
                if c.execute("UPDATE search_chunk SET emb = ? WHERE id = ? AND emb IS NULL", params![blob, id])? == 1 {
                    shift.waiting -= 1;
                    shift.embedded += i64::from(blob.len() == BLOB_LEN);
                }
            }
            shift_counts(c, shift)
        })
    }

    /// A new model: every chunk waits again.
    pub fn reset_embeddings(&mut self) -> Result<()> {
        self.tx(|c| {
            c.execute("UPDATE search_chunk SET emb = NULL WHERE emb IS NOT NULL", [])?;
            stale_counts(c)
        })
    }

    /// The `limit` chunks nearest to `q` within `scope` with a cosine of at least `floor`, best first.
    pub fn nearest(&self, q: &[f32], scope: &Scope, limit: usize, floor: f32) -> Result<Vec<Near>> {
        let (mut near, _) = self.nearest_spread(q, scope, limit)?;
        near.retain(|n| n.cos >= floor);
        Ok(near)
    }

    /// The `limit` nearest chunks, best first, and how the cosines of every chunk in scope spread: a query's own
    /// baseline, since bge's cosines bunch high and differ by query length.
    pub fn nearest_spread(&self, q: &[f32], scope: &Scope, limit: usize) -> Result<(Vec<Near>, Spread)> {
        let mut sql = String::from(
            "SELECT c.id, c.doc_id, c.emb FROM search_chunk c JOIN search_doc d ON d.id = c.doc_id \
             WHERE length(c.emb) = ?",
        );
        let mut args = vec![SqlValue::Integer(BLOB_LEN as i64)];
        scope_sql(scope, &mut sql, &mut args);
        let mut st = self.conn.prepare(&sql)?;
        let mut rows = st.query(params_from_iter(args))?;
        let mut heap: BinaryHeap<Least> = BinaryHeap::with_capacity(limit + 1);
        let (mut n, mut sum, mut sq) = (0usize, 0f64, 0f64);
        while let Some(r) = rows.next()? {
            let cos = dot_blob(q, r.get_ref(2)?.as_blob().map_err(rusqlite::Error::from)?);
            n += 1;
            sum += cos as f64;
            sq += (cos as f64) * (cos as f64);
            if heap.len() >= limit && heap.peek().is_some_and(|m| cos <= m.0.cos) {
                continue;
            }
            heap.push(Least(Near { chunk_id: r.get(0)?, doc_id: r.get(1)?, cos }));
            if heap.len() > limit {
                heap.pop();
            }
        }
        let mut out: Vec<Near> = heap.into_iter().map(|l| l.0).collect();
        out.sort_by(|a, b| b.cos.total_cmp(&a.cos));
        let mean = if n == 0 { 0.0 } else { sum / n as f64 };
        let sd = if n < 2 { 0.0 } else { ((sq / n as f64) - mean * mean).max(0.0).sqrt() };
        Ok((out, Spread { mean: mean as f32, sd: sd as f32, n }))
    }

    /// The vectors of these docs' chunks.
    pub fn doc_vectors(&self, doc_ids: &[i64]) -> Result<Vec<(i64, Vec<f32>)>> {
        if doc_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut st = self.conn.prepare(&format!(
            "SELECT doc_id, emb FROM search_chunk WHERE doc_id IN ({}) AND length(emb) = {BLOB_LEN} ORDER BY doc_id, n",
            marks(doc_ids.len())
        ))?;
        let rows = st.query_map(params_from_iter(doc_ids), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (d, b) = row?;
            if let Some(v) = embed::from_blob(&b) {
                out.push((d, v));
            }
        }
        Ok(out)
    }
}

/// (embedded, waiting): chunks with a vector, and chunks still waiting for one.
fn counted(c: &rusqlite::Connection) -> rusqlite::Result<(i64, i64)> {
    c.query_row(
        "SELECT (SELECT count(*) FROM search_chunk WHERE length(emb) = ?1), \
         (SELECT count(*) FROM search_chunk WHERE emb IS NULL)",
        [BLOB_LEN as i64],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}
