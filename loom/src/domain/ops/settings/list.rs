//! A list setting's entries, comma separated, each known by its name: for a repo grant the `owner/name` before its
//! GitHub id and checks digest. What adding or removing entries makes of a list, and how two lists differ.

use crate::error::{Error, Result};

/// The entries of `list`, in order.
pub fn entries(list: &str) -> Vec<&str> {
    list.split(',').map(str::trim).filter(|e| !e.is_empty()).collect()
}

/// The name an entry is known by: all before its first `@`.
pub fn name(entry: &str) -> &str {
    entry.split('@').next().unwrap_or_default().trim()
}

fn same_name(a: &str, b: &str) -> bool {
    name(a).eq_ignore_ascii_case(name(b))
}

/// `list` with each entry of `added`, in place of the entry of the same name if it has one; sorted when `sorted`.
pub fn with(list: &str, added: &str, sorted: bool) -> String {
    let mut out = entries(list);
    for entry in entries(added) {
        match out.iter().position(|e| same_name(e, entry)) {
            Some(i) => out[i] = entry,
            None => out.push(entry),
        }
    }
    if sorted {
        out.sort_unstable();
    }
    out.join(",")
}

/// `list` without the entries named `names`. Refused when a name is not in it, so a typo never passes as done.
pub fn without(key: &str, list: &str, names: &[String]) -> Result<String> {
    let held = entries(list);
    if let Some(missing) = names.iter().find(|n| !held.iter().any(|e| same_name(e, n))) {
        return Err(Error::usage(format!("{missing} is not in {key}")));
    }
    let kept: Vec<&str> = held.into_iter().filter(|e| !names.iter().any(|n| same_name(e, n))).collect();
    Ok(kept.join(","))
}

/// How a list changes, entry by entry.
#[derive(Debug, Default, PartialEq)]
pub struct Diff<'a> {
    /// Entries under a name the list didn't hold.
    pub added: Vec<&'a str>,
    /// Entries that take the place of a different one under the same name.
    pub replaced: Vec<&'a str>,
    /// Entries whose name the new list no longer holds.
    pub removed: Vec<&'a str>,
    /// How many entries the new list holds.
    pub count: usize,
}

/// How `before` becomes `after`.
pub fn diff<'a>(before: &'a str, after: &'a str) -> Diff<'a> {
    let (old, new) = (entries(before), entries(after));
    let mut d = Diff { count: new.len(), ..Diff::default() };
    for &entry in &new {
        match old.iter().find(|o| same_name(o, entry)) {
            None => d.added.push(entry),
            Some(o) if *o != entry => d.replaced.push(entry),
            Some(_) => {}
        }
    }
    d.removed = old.into_iter().filter(|o| !new.iter().any(|e| same_name(o, e))).collect();
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An added entry takes the place of the one under its name; a removed name must be there.
    #[test]
    fn entries_are_added_and_removed_by_name() {
        assert_eq!(with("a/x@1,b/y@2", "c/z@3,a/x@9", true), "a/x@9,b/y@2,c/z@3");
        assert_eq!(with("qa,prod", "dev", false), "qa,prod,dev");
        assert_eq!(without("k", "a/x@1,b/y@2", &["A/X".into()]).unwrap(), "b/y@2");
        assert!(without("k", "a/x@1", &["b/y".into()]).unwrap_err().message.contains("b/y is not in k"));
    }

    /// A diff names what is added, what takes another's place, and what goes, and counts what is left.
    #[test]
    fn a_diff_is_by_name() {
        let d = diff("a/x@1,b/y@2,c/z@3", "a/x@1,b/y@5,d/w@4");
        assert_eq!(d, Diff { added: vec!["d/w@4"], replaced: vec!["b/y@5"], removed: vec!["c/z@3"], count: 3 });
    }
}
