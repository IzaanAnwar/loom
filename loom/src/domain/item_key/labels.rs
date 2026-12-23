//! The labels `loom work rekey` gave items, in what loom shows. An item keeps the id it was created with in every
//! record and event; people and agents see its label. Reading any id or label back is the store's
//! (`store::label::resolve`), wherever an item is looked up; nothing is rewritten on the way in.
//!
//! What loom prints, serves or hands the apps names each moved item by its label now (`Labels::text`,
//! `Labels::json`); the CLI's own lines go through the labels installed for the process (`install`, `shown`,
//! `outln!`, `errln!`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::RwLock;

use serde_json::Value;

use crate::domain::model::WorkLabel;
use crate::error::Result;
use crate::store::Reader;

/// Where output keeps what was written: an item's earlier labels and an imported item's id at its source.
pub const KEEP_FIELDS: &[&str] = &["also_known_as", "ext_ref"];

/// A text line that lists an item's earlier labels, left as written.
pub const ALSO_KNOWN_AS: &str = "also known as";

/// The label of every moved item, by the id it was created with.
#[derive(Clone, Debug, Default)]
pub struct Labels {
    shown: BTreeMap<String, String>,
}

static INSTALLED: RwLock<Option<Labels>> = RwLock::new(None);

/// The labels every line this process prints is shown with (`shown`): the CLI installs them once it opened the store,
/// and a long-running process (`loom serve`) again whenever the store changed.
pub fn install(labels: Labels) {
    *INSTALLED.write().unwrap_or_else(|e| e.into_inner()) = Some(labels);
}

/// `s` as this process shows it: each moved item by its label, once labels are installed; as written before.
pub fn shown(s: &str) -> Cow<'_, str> {
    INSTALLED.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(Cow::Borrowed(s), |l| l.text(s))
}

impl Labels {
    pub fn load(r: &dyn Reader) -> Result<Labels> {
        Ok(Labels::new(r.work_labels()?))
    }

    pub fn new(rows: impl IntoIterator<Item = WorkLabel>) -> Labels {
        Labels { shown: rows.into_iter().filter(|r| r.current).map(|r| (r.work_id, r.label)).collect() }
    }

    pub fn is_empty(&self) -> bool {
        self.shown.is_empty()
    }

    /// Each moved item's created id and the label it is shown with.
    pub fn moved(&self) -> impl Iterator<Item = (&str, &str)> {
        self.shown.iter().map(|(id, label)| (id.as_str(), label.as_str()))
    }

    /// The label `id` (an item's created id) is shown with.
    pub fn show<'a>(&'a self, id: &'a str) -> &'a str {
        self.shown.get(id).map_or(id, String::as_str)
    }

    /// `s` with each mention of a moved item's created id as its label now. A mention is the whole id as created,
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
            let starts = b[i].is_ascii_alphabetic() && (i == 0 || !joins(b[i - 1]));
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
