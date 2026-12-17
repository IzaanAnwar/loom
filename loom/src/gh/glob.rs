//! Path globs, as loom.toml's `paths` and tag patterns use them.

/// `*` matches within one path segment, `**` any number of segments; everything else is literal.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let p: Vec<&str> = pattern.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    segments(&p, &s)
}

fn segments(p: &[&str], s: &[&str]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((&"**", rest)) => (0..=s.len()).any(|i| segments(rest, &s[i..])),
        Some((head, rest)) => s
            .split_first()
            .is_some_and(|(first, tail)| segment(head.as_bytes(), first.as_bytes()) && segments(rest, tail)),
    }
}

fn segment(p: &[u8], s: &[u8]) -> bool {
    match p.iter().position(|&c| c == b'*') {
        None => p == s,
        Some(star) => {
            let (pre, post) = (&p[..star], &p[star + 1..]);
            s.starts_with(pre) && (pre.len()..=s.len()).any(|i| segment(post, &s[i..]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("**/billing/**", "internal/billing/charge.go"));
        assert!(glob_match("**/billing/**", "billing/x"));
        assert!(!glob_match("**/billing/**", "internal/billingx/charge.go"));
        assert!(glob_match("**/*.sql", "loom/schema.sql"));
        assert!(glob_match("**/*.sql", "a.sql"));
        assert!(!glob_match("**/security/**", "src/lib/email-security/x.ts"));
        assert!(glob_match("src/main/resources/db/migration/*", "src/main/resources/db/migration/V140__x.sql"));
        assert!(glob_match("V*__*.sql", "V140__add.sql"));
        assert!(!glob_match("V*__*.sql", "V140_add.sql"));
    }
}
