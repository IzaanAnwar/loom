//! A SKILL.md's frontmatter: its name, description, author and licence.

/// The `key: value` pairs of a SKILL.md's YAML frontmatter, as far as skills use YAML: plain, quoted and folded
/// (`>`, `|`) scalars, and one level of nesting read as `parent.key`.
pub struct Frontmatter(Vec<(String, String)>);

impl Frontmatter {
    pub fn parse(text: &str) -> Frontmatter {
        let mut lines = text.lines();
        if lines.next().map(str::trim) != Some("---") {
            return Frontmatter(Vec::new());
        }
        let body: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
        let mut pairs = Vec::new();
        let mut parent: Option<String> = None;
        let mut i = 0;
        while i < body.len() {
            let line = body[i];
            i += 1;
            let indent = line.len() - line.trim_start().len();
            let Some((key, value)) = line.trim().split_once(':') else { continue };
            if indent == 0 {
                parent = None;
            }
            let key = match (&parent, indent > 0) {
                (Some(p), true) => format!("{p}.{}", key.trim()),
                _ => key.trim().to_string(),
            };
            let value = value.trim();
            let nested = body.get(i).is_some_and(|next| leading(next) > indent && next.contains(':'));
            if value.is_empty() && nested {
                parent = Some(key);
                continue;
            }
            let mut continued = Vec::new();
            while i < body.len()
                && (body[i].trim().is_empty() || leading(body[i]) > indent)
                && !value.starts_with(['"', '\''])
            {
                continued.push(body[i].trim());
                i += 1;
            }
            let full = match value {
                "" | ">" | "|" | ">-" | "|-" => continued.join(" "),
                v => std::iter::once(v).chain(continued).collect::<Vec<_>>().join(" "),
            };
            pairs.push((key, unquote(full.trim())));
        }
        Frontmatter(pairs)
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).filter(|v| !v.is_empty())
    }
}

fn leading(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

fn unquote(v: &str) -> String {
    let quoted =
        v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')));
    if quoted { v[1..v.len() - 1].replace("\\\"", "\"") } else { v.to_string() }
}

#[cfg(test)]
mod tests {
    use super::Frontmatter;

    #[test]
    fn reads_plain_quoted_folded_and_nested_values() {
        let text = "---\nname: x\ndescription: >\n  Folded line one\n  and two.\nlicense: \"MIT\"\nmetadata:\n  author: Ada\n---\nbody";
        let f = Frontmatter::parse(text);
        assert_eq!(f.get("name").as_deref(), Some("x"));
        assert_eq!(f.get("description").as_deref(), Some("Folded line one and two."));
        assert_eq!(f.get("license").as_deref(), Some("MIT"));
        assert_eq!(f.get("metadata.author").as_deref(), Some("Ada"));
        assert!(Frontmatter::parse("no frontmatter").get("name").is_none());
    }
}
