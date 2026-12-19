//! The labels `loom work rekey` gave items, at loom's doors. An item keeps the id it was created with in every
//! record and event; people and agents see its label and may name it by any label it ever had.
//!
//! In: a label becomes the item's id only where an item id belongs (an argument, a field or a route parameter
//! named in `ITEM_ARGS` / `ITEM_FIELDS`); titles, bodies, paths and a child command's arguments are never read.
//! Out: what loom prints, serves or hands the apps names each moved item by its label now (`Labels::text`,
//! `Labels::json`); stored data never changes.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::Value;

use crate::domain::model::WorkLabel;
use crate::error::Result;
use crate::store::Reader;

/// The CLI arguments that name an item (clap ids, the field names): `loom work show <id>`, `--work`, `--parent`. A
/// claim's target may be a branch, so the claim reads its own (`ops::claim`).
pub const ITEM_ARGS: &[&str] = &["id", "ids", "work", "work_id", "parent", "parent_id", "blocked_by", "after", "epic"];

/// The JSON fields that name an item, in a desktop operation's arguments, a board request's body or its query.
pub const ITEM_FIELDS: &[&str] = &[
    "id",
    "ids",
    "work",
    "work_id",
    "work_ids",
    "parent",
    "parent_id",
    "blocked_by",
    "after",
    "before",
    "epic",
    "local_id",
];

/// Where output keeps what was written: an item's earlier labels and an imported item's id at its source.
pub const KEEP_FIELDS: &[&str] = &["also_known_as", "ext_ref"];

/// A text line that lists an item's earlier labels, left as written.
pub const ALSO_KNOWN_AS: &str = "also known as";

/// Every label of every moved item: each one's label now, and which item every label names.
#[derive(Clone, Debug, Default)]
pub struct Labels {
    /// Created id -> label now.
    shown: BTreeMap<String, String>,
    /// Label, upper case -> created id.
    named: BTreeMap<String, String>,
}

impl Labels {
    pub fn load(r: &dyn Reader) -> Result<Labels> {
        Ok(Labels::new(r.work_labels()?))
    }

    pub fn new(rows: impl IntoIterator<Item = WorkLabel>) -> Labels {
        let mut out = Labels::default();
        for row in rows {
            if row.current {
                out.shown.insert(row.work_id.clone(), row.label.clone());
            }
            out.named.insert(row.label.to_ascii_uppercase(), row.work_id);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.named.is_empty()
    }

    /// The label `id` (an item's created id) is shown with.
    pub fn show<'a>(&'a self, id: &'a str) -> &'a str {
        self.shown.get(id).map_or(id, String::as_str)
    }

    /// The created id of the item `value` names when it is a label (any case), else `value`; a comma list item by
    /// item.
    pub fn item<'a>(&self, value: &'a str) -> Cow<'a, str> {
        if self.named.is_empty() || !value.contains('-') {
            return Cow::Borrowed(value);
        }
        let one = |part: &str| self.named.get(&part.trim().to_ascii_uppercase()).cloned();
        if !value.contains(',') {
            return one(value).map_or(Cow::Borrowed(value), Cow::Owned);
        }
        let parts: Vec<Option<String>> = value.split(',').map(one).collect();
        if parts.iter().all(Option::is_none) {
            return Cow::Borrowed(value);
        }
        let joined = value.split(',').zip(parts).map(|(p, now)| now.unwrap_or_else(|| p.to_string()));
        Cow::Owned(joined.collect::<Vec<_>>().join(","))
    }

    /// `v`, a request's arguments, with each label in an `ITEM_FIELDS` field as its item's created id.
    pub fn resolve_fields(&self, v: &mut Value) {
        if self.named.is_empty() {
            return;
        }
        match v {
            Value::Object(fields) => {
                for (name, field) in fields.iter_mut() {
                    if ITEM_FIELDS.contains(&name.as_str()) {
                        self.resolve_values(field);
                    } else {
                        self.resolve_fields(field);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| self.resolve_fields(i)),
            _ => {}
        }
    }

    fn resolve_values(&self, v: &mut Value) {
        match v {
            Value::String(s) => {
                if let Cow::Owned(now) = self.item(s) {
                    *s = now;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| self.resolve_values(i)),
            other => self.resolve_fields(other),
        }
    }

    /// `s` with each mention of a moved item's created id as its label now. A mention is the whole id, upper case,
    /// where a word starts; one that is part of a path (`ITEM-1/notes.md`, `ITEM-1.md`) or a branch-like name
    /// (`ITEM-1-fix`) is left, and so is a line that lists earlier labels (`ALSO_KNOWN_AS`).
    pub fn text<'a>(&self, s: &'a str) -> Cow<'a, str> {
        if self.shown.is_empty() {
            return Cow::Borrowed(s);
        }
        let b = s.as_bytes();
        let mut out = String::new();
        let mut copied = 0;
        let mut i = 0;
        let mut keep_line = s.trim_start().starts_with(ALSO_KNOWN_AS);
        while i < b.len() {
            if b[i] == b'\n' {
                keep_line = s[i + 1..].trim_start().starts_with(ALSO_KNOWN_AS);
                i += 1;
                continue;
            }
            let starts = b[i].is_ascii_uppercase() && (i == 0 || !joins(b[i - 1]));
            if !keep_line
                && starts
                && let Some(end) = id_end(b, i)
                && !part_of_name(b, end)
                && let Some(label) = self.shown.get(&s[i..end])
            {
                out.push_str(&s[copied..i]);
                out.push_str(label);
                copied = end;
                i = end;
                continue;
            }
            i += 1;
        }
        if copied == 0 {
            return Cow::Borrowed(s);
        }
        out.push_str(&s[copied..]);
        Cow::Owned(out)
    }

    /// `v` as `text` shows it, in every string and every key that is a whole id, but for `KEEP_FIELDS`.
    pub fn json(&self, v: &mut Value) {
        if self.shown.is_empty() {
            return;
        }
        match v {
            Value::String(s) => {
                if let Cow::Owned(now) = self.text(s) {
                    *s = now;
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|i| self.json(i)),
            Value::Object(fields) => {
                let moved: Vec<String> = fields.keys().filter(|k| self.shown.contains_key(*k)).cloned().collect();
                for k in moved {
                    if let Some(field) = fields.remove(&k) {
                        fields.insert(self.show(&k).to_string(), field);
                    }
                }
                for (name, field) in fields.iter_mut() {
                    if !KEEP_FIELDS.contains(&name.as_str()) {
                        self.json(field);
                    }
                }
            }
            _ => {}
        }
    }
}

/// A byte that makes the next one part of the same word or name.
fn joins(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'\\' | b'.')
}

/// The end of the `KEY-n` id at `i`, if one starts there.
fn id_end(b: &[u8], i: usize) -> Option<usize> {
    let word = b[i..].iter().take_while(|c| c.is_ascii_alphanumeric()).count();
    if b.get(i + word) != Some(&b'-') {
        return None;
    }
    let digits = b[i + word + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
    (digits > 0).then_some(i + word + 1 + digits)
}

/// Whether what follows the id at `end` makes it part of a longer name: a word, a directory, a file or a branch.
fn part_of_name(b: &[u8], end: usize) -> bool {
    let next = b.get(end).copied();
    let then = b.get(end + 1).is_some_and(u8::is_ascii_alphanumeric);
    match next {
        Some(c) if c.is_ascii_alphanumeric() || c == b'_' || c == b'/' || c == b'\\' => true,
        Some(b'.' | b'-') => then,
        _ => false,
    }
}
