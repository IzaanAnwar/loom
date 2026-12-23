//! A list setting's entries, comma separated. A plain list knows each entry whole; a repo grant knows each by its
//! name, the `owner/name` before its GitHub id and checks digest. What adding or removing entries makes of a list, and
//! how two lists differ. Letter case never makes two entries differ, as GitHub ignores it in names.

use crate::error::{Error, Result};

/// How a list knows its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Whole,
    /// The repo name before the first `@`.
    Name,
}

/// The entries of `list`, in order.
pub fn entries(list: &str) -> Vec<&str> {
    list.split(',').map(str::trim).filter(|e| !e.is_empty()).collect()
}

/// The name a repo grant's entry is known by: all before its first `@`.
pub fn name(entry: &str) -> &str {
    entry.split('@').next().unwrap_or_default().trim()
}

/// A repo grant entry's GitHub id: between its `@` and any `#`.
pub fn id(entry: &str) -> Option<&str> {
    entry.split_once('@').and_then(|(_, rest)| rest.split('#').next())
}

fn key(entry: &str, by: By) -> &str {
    match by {
        By::Whole => entry,
        By::Name => name(entry),
    }
}

fn same(a: &str, b: &str, by: By) -> bool {
    key(a, by).eq_ignore_ascii_case(key(b, by))
}

/// `list` with each entry of `added`, in place of a different entry under the same key; sorted when `sorted`.
pub fn with(list: &str, added: &str, by: By, sorted: bool) -> String {
    let mut out = entries(list);
    for entry in entries(added) {
        match out.iter().position(|e| same(e, entry, by)) {
            Some(i) if !out[i].eq_ignore_ascii_case(entry) => out[i] = entry,
            Some(_) => {}
            None => out.push(entry),
        }
    }
    if sorted {
        out.sort_unstable();
    }
    out.join(",")
}

/// `list` without the entries `gone` names: by key, and for a repo named with its `@id`, by that id too. Refused when
/// one names no entry, so a typo never passes as done.
pub fn without(setting: &str, list: &str, gone: &[String], by: By) -> Result<String> {
    let held = entries(list);
    let names = |e: &str, g: &str| same(e, g, by) && (by == By::Whole || id(g).is_none_or(|i| id(e) == Some(i)));
    if let Some(missing) = gone.iter().find(|g| !held.iter().any(|e| names(e, g))) {
        return Err(Error::usage(format!("{missing} is not in {setting}")));
    }
    let kept: Vec<&str> = held.into_iter().filter(|e| !gone.iter().any(|g| names(e, g))).collect();
    Ok(kept.join(","))
}

/// How a list changes, entry by entry.
#[derive(Debug, Default, PartialEq)]
pub struct Diff<'a> {
    /// Entries under a key the list didn't hold.
    pub added: Vec<&'a str>,
    /// Entries that take the place of a different one under the same key: (the one before, the one after).
    pub replaced: Vec<(&'a str, &'a str)>,
    /// Entries whose key the new list no longer holds.
    pub removed: Vec<&'a str>,
    /// How many entries the new list holds.
    pub count: usize,
}

impl Diff<'_> {
    /// Whether nothing changes.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.replaced.is_empty() && self.removed.is_empty()
    }
}

/// How `before` becomes `after`.
pub fn diff<'a>(before: &'a str, after: &'a str, by: By) -> Diff<'a> {
    let (old, new) = (entries(before), entries(after));
    let mut d = Diff { count: new.len(), ..Diff::default() };
    for &entry in &new {
        match old.iter().find(|o| same(o, entry, by)) {
            None => d.added.push(entry),
            Some(o) if !o.eq_ignore_ascii_case(entry) => d.replaced.push((o, entry)),
            Some(_) => {}
        }
    }
    d.removed = old.into_iter().filter(|o| !new.iter().any(|e| same(o, e, by))).collect();
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An added entry takes the place of a different one under its key; a case-only change keeps the one held.
    #[test]
    fn entries_are_added_by_key() {
        assert_eq!(with("a/x@1,b/y@2", "c/z@3,a/x@9", By::Name, true), "a/x@9,b/y@2,c/z@3");
        assert_eq!(with("a/x@1", "A/X@1", By::Name, true), "a/x@1");
        assert_eq!(with("qa,prod", "dev,QA", By::Whole, false), "qa,prod,dev");
        assert_eq!(with("dev", "dev@x", By::Whole, false), "dev,dev@x", "a plain list knows entries whole");
    }

    /// A removed name must be there, and a repo named with its id must hold that id.
    #[test]
    fn entries_are_removed_by_key_and_id() {
        assert_eq!(without("k", "a/x@1,b/y@2", &["A/X".into()], By::Name).unwrap(), "b/y@2");
        assert_eq!(without("k", "a/x@1#d,b/y@2", &["a/x@1".into()], By::Name).unwrap(), "b/y@2");
        assert!(without("k", "a/x@1", &["a/x@5".into()], By::Name).unwrap_err().message.contains("a/x@5 is not in k"));
        assert!(without("k", "a/x@1", &["b/y".into()], By::Name).unwrap_err().message.contains("b/y is not in k"));
        assert!(without("k", "dev", &["dev@x".into()], By::Whole).is_err());
    }

    /// A diff names what is added, what takes another's place, and what goes, and counts what is left.
    #[test]
    fn a_diff_is_by_key() {
        let d = diff("a/x@1,b/y@2,c/z@3", "A/X@1,b/y@5,d/w@4", By::Name);
        let want = Diff { added: vec!["d/w@4"], replaced: vec![("b/y@2", "b/y@5")], removed: vec!["c/z@3"], count: 3 };
        assert_eq!(d, want);
        assert!(diff("*", "*", By::Name).is_empty() && diff("", "", By::Name).is_empty());
    }
}
