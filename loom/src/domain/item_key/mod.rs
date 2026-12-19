//! Item ids are `<KEY>-<n>`. A project's items take its key (`[work.projects.<name>] key`) and count on their own;
//! an item in a repo no project names takes `[work] prefix`. `ItemKeys` is the one reader of ids, in text, a
//! branch or an argument, and `resolve` the one answer to which item an id names: the id it was created with, or any
//! label `loom work rekey` gave it (`Labels`).

mod labels;
mod plan;
mod projects;

pub use labels::{ALSO_KNOWN_AS, KEEP_FIELDS, Labels, install, shown};
pub use plan::plan_ids;
pub use projects::{key_for_repo, key_of, key_shaped, normalize, number_of, project, project_of, validate};

use crate::config::Config;
use crate::error::Result;
use crate::store::Reader;

/// The longest item id loom takes from another laptop or the hub (an envelope's `work`, a label a snapshot or a
/// shared board part carries).
pub const ID_MAX: usize = 64;

/// `s` has an item id's shape as it travels between laptops: a key of ASCII letters or digits, `-`, then digits, at
/// most `ID_MAX` in all. The one check for an id that arrives from elsewhere, before anything shows or keeps it.
pub fn id_shaped(s: &str) -> bool {
    s.len() <= ID_MAX
        && s.split_once('-').is_some_and(|(key, n)| {
            !key.is_empty()
                && key.bytes().all(|b| b.is_ascii_alphanumeric())
                && !n.is_empty()
                && n.bytes().all(|b| b.is_ascii_digit())
        })
}

/// The keys ids are read with, upper case, longest first.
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
                out.push(k.to_ascii_uppercase());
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

    /// `word` upper case, when it is a key (any case).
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

/// The created id of the item `id` names: `id` itself, or a label it has or had.
pub fn resolve(r: &dyn Reader, id: &str) -> Result<Option<String>> {
    r.resolve_work_id(id)
}

/// `ids` that name an item, each as the item's created id, distinct, in order.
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

#[cfg(test)]
mod tests;
