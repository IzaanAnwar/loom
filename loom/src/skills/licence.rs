//! Whether a skill's licence lets loom ship it. Two things count, and nothing else: an SPDX id the skill or its plugin
//! declares (`license: MIT`), exactly one loom knows to be permissive; or a LICENSE file whose whole text is a
//! standard permissive licence, its copyright lines and a title aside. A file that starts like MIT and adds terms,
//! a compound expression, or anything else is for a person to read.

use serde::Serialize;

/// SPDX ids that let loom ship a skill with its notice, compared without case.
const PERMISSIVE_SPDX: &[&str] =
    &["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "ISC", "MPL-2.0", "Unlicense", "CC0-1.0", "Zlib"];

/// Standard licence texts a LICENSE file may be, whole.
const TEXTS: &[(&str, &str)] = &[
    ("MIT", include_str!("licences/MIT.txt")),
    ("ISC", include_str!("licences/ISC.txt")),
    ("Apache-2.0", include_str!("licences/Apache-2.0.txt")),
];
/// A title line before the text (`MIT License`, `ISC License (ISC)`) is at most this many words.
const TITLE_WORDS: usize = 6;

/// A skill's licence as the report shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Licence {
    /// The SPDX id, the declaration as written, or what was found.
    pub name: String,
    /// loom may ship it (crediting it in THIRD_PARTY_NOTICES.md).
    pub allows: bool,
}

/// The licence from what the skill (or its plugin) declares and the LICENSE file beside it. A declaration decides
/// when it is there: an exact permissive SPDX id allows, any other declaration is for review.
pub fn of(declared: Option<&str>, file: Option<&str>) -> Licence {
    if let Some(d) = declared.map(str::trim).filter(|d| !d.is_empty()) {
        return match PERMISSIVE_SPDX.iter().find(|id| id.eq_ignore_ascii_case(d)) {
            Some(id) => Licence { name: (*id).to_string(), allows: true },
            None => Licence { name: d.chars().take(60).collect(), allows: false },
        };
    }
    match file {
        Some(text) => match standard(text) {
            Some(id) => Licence { name: format!("{id} (LICENSE file, standard text)"), allows: true },
            None => Licence { name: "LICENSE file with its own terms".into(), allows: false },
        },
        None => Licence { name: "none found".into(), allows: false },
    }
}

/// The standard licence `text` is, whole: the same words in the same order once copyright lines are dropped, with at
/// most a short title before them.
pub fn standard(text: &str) -> Option<&'static str> {
    let got = words(text);
    TEXTS.iter().find_map(|(id, t)| {
        let want = words(t);
        let title = got.len().checked_sub(want.len())?;
        let titled = title <= TITLE_WORDS && got[..title].iter().any(|w| w == "license" || w == "licence");
        (got[title..] == want[..] && (title == 0 || titled)).then_some(*id)
    })
}

/// The text's words, lower case, without punctuation or copyright lines.
fn words(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.trim_start().to_ascii_lowercase().starts_with("copyright"))
        .flat_map(|l| l.split(|c: char| !c.is_alphanumeric()))
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{of, standard};

    #[test]
    fn only_exact_permissive_declarations_allow() {
        assert!(of(Some("MIT"), None).allows);
        assert!(of(Some("apache-2.0"), None).allows);
        for d in ["MIT OR GPL-3.0", "Complete terms in LICENSE.txt", "Proprietary", "MIT License"] {
            assert!(!of(Some(d), Some(include_str!("licences/MIT.txt"))).allows, "{d}: a declaration decides");
        }
    }

    #[test]
    fn a_licence_file_allows_only_as_a_whole_standard_text() {
        let mit = include_str!("licences/MIT.txt");
        let titled = format!("MIT License\n\nCopyright (c) 2026 Ada Example\n\n{mit}");
        assert_eq!(standard(&titled), Some("MIT"));
        assert!(of(None, Some(&titled)).allows);
        let more = format!("{titled}\nRedistribution is not permitted.\n");
        assert!(!of(None, Some(&more)).allows, "extra terms after the text");
        let header_only = "MIT License\n\nCopyright (c) Acme Tools\n";
        assert!(!of(None, Some(header_only)).allows, "a title is not the licence");
        assert_eq!(of(None, None).name, "none found");
    }
}
