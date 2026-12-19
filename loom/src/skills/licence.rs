//! Whether a skill's licence lets loom ship it. Only a declaration decides: an SPDX id the skill's frontmatter or its
//! plugin's manifest declares (`license: MIT`), exactly one loom knows to be permissive. A LICENSE file alone, a
//! compound expression or any other declaration is for a person to read and confirm: a file's text is never matched.

use serde::Serialize;

/// SPDX ids that let loom ship a skill with its notice, compared without case.
const PERMISSIVE_SPDX: &[&str] =
    &["MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "ISC", "MPL-2.0", "Unlicense", "CC0-1.0", "Zlib"];

/// A skill's licence as the report shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Licence {
    /// The SPDX id, the declaration as written, or what was found.
    pub name: String,
    /// loom may ship it (crediting it in THIRD_PARTY_NOTICES.md).
    pub allows: bool,
}

/// The licence from what the skill (or its plugin) declares, and whether a LICENSE file sits beside it.
pub fn of(declared: Option<&str>, has_file: bool) -> Licence {
    if let Some(d) = declared.map(str::trim).filter(|d| !d.is_empty()) {
        return match PERMISSIVE_SPDX.iter().find(|id| id.eq_ignore_ascii_case(d)) {
            Some(id) => Licence { name: (*id).to_string(), allows: true },
            None => Licence { name: d.chars().take(60).collect(), allows: false },
        };
    }
    let name = if has_file { "a LICENSE file, not a declaration" } else { "none found" };
    Licence { name: name.into(), allows: false }
}

#[cfg(test)]
mod tests {
    use super::of;

    #[test]
    fn only_an_exact_permissive_declaration_allows() {
        assert!(of(Some("MIT"), false).allows);
        assert!(of(Some("apache-2.0"), true).allows);
        for d in ["MIT OR GPL-3.0", "Complete terms in LICENSE.txt", "Proprietary", "MIT License"] {
            assert!(!of(Some(d), true).allows, "{d}: a declaration decides");
        }
    }

    #[test]
    fn a_licence_file_alone_is_for_a_person_to_confirm() {
        let file = of(None, true);
        assert!(!file.allows, "however standard its text looks, a file is read by a person");
        assert_eq!(file.name, "a LICENSE file, not a declaration");
        assert_eq!(of(None, false).name, "none found");
    }
}
