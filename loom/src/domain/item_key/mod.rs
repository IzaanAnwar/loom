//! Item ids are `<KEY>-<n>`. A project's items take its key (`[work.projects.<name>] key`) and count on their own;
//! an item in a repo no project names takes `[work] prefix`. `ItemKeys` is the one reader of ids, in text, a
//! branch or an argument, and `resolve` the one answer to which item an id names now: an id `loom work rekey` moved
//! keeps naming its item through its alias.

mod plan;
mod projects;

pub use plan::plan_ids;
pub use projects::{key_for_repo, key_of, key_shaped, project, project_of, validate};

use crate::config::Config;
use crate::error::Result;
use crate::store::Reader;

/// The keys ids are read with, longest first, each in its configured spelling.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemKeys {
    keys: Vec<String>,
}

impl ItemKeys {
    pub fn new<S: AsRef<str>>(keys: impl IntoIterator<Item = S>) -> ItemKeys {
        let mut out: Vec<String> = Vec::new();
        for k in keys {
            let k = k.as_ref();
            if !k.is_empty() && !out.iter().any(|o| o.eq_ignore_ascii_case(k)) {
                out.push(k.to_string());
            }
        }
        out.sort_by_key(|k| std::cmp::Reverse(k.len()));
        ItemKeys { keys: out }
    }

    /// The configured keys: `[work] prefix` and every project's.
    pub fn of(cfg: &Config) -> ItemKeys {
        ItemKeys::new(
            std::iter::once(cfg.work.prefix.as_str()).chain(cfg.work.projects.values().map(|p| p.key.as_str())),
        )
    }

    /// The configured keys and those the store's items and aliases carry: a key no project has any more still
    /// reads the ids written with it.
    pub fn load(cfg: &Config, r: &dyn Reader) -> Result<ItemKeys> {
        Ok(ItemKeys::with(cfg, &r.item_keys()?))
    }

    /// The configured keys and `stored`, the keys the store's ids carry.
    pub fn with(cfg: &Config, stored: &[String]) -> ItemKeys {
        ItemKeys::new(ItemKeys::of(cfg).keys.iter().chain(stored))
    }

    pub fn keys(&self) -> &[String] {
        &self.keys
    }

    /// `word` in its configured spelling, when it is a key (any case).
    pub fn canonical(&self, word: &str) -> Option<&str> {
        self.keys.iter().find(|k| k.eq_ignore_ascii_case(word)).map(String::as_str)
    }

    /// The id `s` starts with, and the bytes it takes: a key in any case, `-`, then digits that no letter or digit
    /// follows (`ENG-12,` and `eng-12-fix` are `ENG-12`; `ENG-12a` is none).
    pub fn id_at(&self, s: &str) -> Option<(String, usize)> {
        let word = s.bytes().take_while(u8::is_ascii_alphanumeric).count();
        if word == 0 || !s.as_bytes()[0].is_ascii_alphabetic() || s.as_bytes().get(word) != Some(&b'-') {
            return None;
        }
        let key = self.canonical(&s[..word])?;
        let digits = s[word + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let end = word + 1 + digits;
        if digits == 0 || s.as_bytes().get(end).is_some_and(u8::is_ascii_alphanumeric) {
            return None;
        }
        Some((format!("{key}-{}", &s[word + 1..end]), end))
    }

    /// `s` as an id when it is one and nothing else.
    pub fn parse(&self, s: &str) -> Option<String> {
        self.id_at(s).filter(|(_, len)| *len == s.len()).map(|(id, _)| id)
    }

    /// Every id `text` names where a word starts, distinct, in order.
    pub fn find(&self, text: &str) -> Vec<String> {
        let b = text.as_bytes();
        let mut out: Vec<String> = Vec::new();
        let mut i = 0;
        while i < b.len() {
            let boundary = i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'-' || b[i - 1] == b'_');
            if boundary
                && b[i].is_ascii_alphabetic()
                && let Some((id, len)) = self.id_at(&text[i..])
            {
                if !out.contains(&id) {
                    out.push(id);
                }
                i += len;
                continue;
            }
            i += 1;
        }
        out
    }

    /// The item a branch named `<key>-<n>-…` is for (any case).
    pub fn from_branch(&self, branch: &str) -> Option<String> {
        self.id_at(branch).map(|(id, _)| id)
    }
}

/// The id of the item `id` names now: `id` while an item has it, else the item an alias moved it to.
pub fn resolve(r: &dyn Reader, id: &str) -> Result<Option<String>> {
    r.resolve_work_id(id)
}

/// `ids` that name an item, each as the item's id now, distinct, in order.
pub fn resolve_all(r: &dyn Reader, ids: impl IntoIterator<Item = String>) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for id in ids {
        if let Some(now) = resolve(r, &id)?
            && !out.contains(&now)
        {
            out.push(now);
        }
    }
    Ok(out)
}

/// An argument that names an item by an id `loom work rekey` moved, with the item's id now: a bare id,
/// `--flag=<id>` or a comma list. `None` when nothing in it moved; an id is never only respelled.
pub fn resolve_arg(r: &dyn Reader, keys: &ItemKeys, arg: &str) -> Result<Option<String>> {
    let (head, list) = match arg.split_once('=') {
        Some((flag, rest)) if flag.starts_with("--") => (format!("{flag}="), rest),
        _ => (String::new(), arg),
    };
    let mut changed = false;
    let mut parts = Vec::new();
    for part in list.split(',') {
        let now = match keys.parse(part) {
            Some(id) => resolve(r, &id)?.filter(|now| *now != id),
            None => None,
        };
        changed |= now.is_some();
        parts.push(now.unwrap_or_else(|| part.to_string()));
    }
    Ok(changed.then(|| format!("{head}{}", parts.join(","))))
}

/// Every string in `v` that names an id `loom work rekey` moved, written as its item's id now (`resolve_arg`): a
/// desktop call's arguments read the item an old id names, whichever field holds it.
pub fn resolve_json(r: &dyn Reader, keys: &ItemKeys, v: &mut serde_json::Value) -> Result<()> {
    use serde_json::Value;
    match v {
        Value::String(s) => {
            if let Some(now) = resolve_arg(r, keys, s)? {
                *s = now;
            }
        }
        Value::Array(items) => {
            for item in items {
                resolve_json(r, keys, item)?;
            }
        }
        Value::Object(fields) => {
            for field in fields.values_mut() {
                resolve_json(r, keys, field)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// `target`, a URL path with its query, with each segment and query value that names a moved id written as its
/// item's id now; `None` when nothing moved.
pub fn resolve_target(r: &dyn Reader, keys: &ItemKeys, target: &str) -> Result<Option<String>> {
    let (path, query) = target.split_once('?').map_or((target, None), |(p, q)| (p, Some(q)));
    let mut changed = false;
    let mut segments = Vec::new();
    for seg in path.split('/') {
        let now = resolve_arg(r, keys, seg)?;
        changed |= now.is_some();
        segments.push(now.unwrap_or_else(|| seg.to_string()));
    }
    let mut out = segments.join("/");
    if let Some(q) = query {
        let mut pairs = Vec::new();
        for pair in q.split('&') {
            let now = match pair.split_once('=') {
                Some((k, v)) => resolve_arg(r, keys, v)?.map(|v| format!("{k}={v}")),
                None => None,
            };
            changed |= now.is_some();
            pairs.push(now.unwrap_or_else(|| pair.to_string()));
        }
        out = format!("{out}?{}", pairs.join("&"));
    }
    Ok(changed.then_some(out))
}

#[cfg(test)]
mod tests;
