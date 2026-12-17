//! Weft references (spec §7.1, `week1-contracts.md` §2.1): `ref = "weft:" type "/" id ["@" version] ["#" rid]
//! ["?" query]`. A ref pins an exact accepted op (`#rid`), or for a Fact a version (`@version`); unpinned means
//! "current". A `cid` is never a reference.

use std::fmt;

use super::id::is_hash_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ref {
    pub ty: String,
    pub id: String,
    pub version: Option<u64>,
    pub rid: Option<String>,
    pub query: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefError {
    Scheme,
    Type,
    Id,
    Version,
    Rid,
}

fn type_ok(t: &str) -> bool {
    !t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

impl Ref {
    /// Parses a ref. The id may itself contain `/` and `:` (a fact key); `@`, `#` and `?` end it.
    pub fn parse(s: &str) -> Result<Ref, RefError> {
        let rest = s.strip_prefix("weft:").ok_or(RefError::Scheme)?;
        let (ty, rest) = rest.split_once('/').ok_or(RefError::Type)?;
        if !type_ok(ty) {
            return Err(RefError::Type);
        }
        let (rest, query) = match rest.split_once('?') {
            Some((r, q)) => (r, Some(q.to_string())),
            None => (rest, None),
        };
        let (rest, rid) = match rest.split_once('#') {
            Some((r, h)) => {
                if !is_hash_id(h) {
                    return Err(RefError::Rid);
                }
                (r, Some(h.to_string()))
            }
            None => (rest, None),
        };
        let (id, version) = match rest.rsplit_once('@') {
            Some((i, v)) => {
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) || (v.len() > 1 && v.starts_with('0')) {
                    return Err(RefError::Version);
                }
                (i, Some(v.parse().map_err(|_| RefError::Version)?))
            }
            None => (rest, None),
        };
        if id.is_empty() || id.contains(['@', '#', '?', ' ']) || id.chars().any(char::is_control) {
            return Err(RefError::Id);
        }
        if version.is_some() && ty != "fact" {
            return Err(RefError::Version);
        }
        Ok(Ref { ty: ty.into(), id: id.into(), version, rid, query })
    }

    /// Pinned to an exact op or a fact version.
    pub fn pinned(&self) -> bool {
        self.rid.is_some() || self.version.is_some()
    }
}

impl fmt::Display for Ref {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "weft:{}/{}", self.ty, self.id)?;
        if let Some(v) = self.version {
            write!(f, "@{v}")?;
        }
        if let Some(r) = &self.rid {
            write!(f, "#{r}")?;
        }
        if let Some(q) = &self.query {
            write!(f, "?{q}")?;
        }
        Ok(())
    }
}

/// The object id a ref names, for read checks; `None` for anything that isn't a `weft:` ref (a blob, a URL).
pub fn object_of(s: &str) -> Option<String> {
    Ref::parse(s).ok().map(|r| r.id)
}
