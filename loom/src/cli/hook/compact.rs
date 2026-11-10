//! CER-317: a compaction summary never keeps a secret's value. PreCompact (`hooks/compact-instructions.md`) tells the
//! summarizer to name where a secret lives instead; after the compaction the new summary is scanned with the mask
//! patterns, and a match warns the session and is recorded as an observed mistake, never with the value.

use super::{Input, mistake, system};
use crate::cli::app::App;
use crate::domain::mask::credential_in;

pub const SECRET_IN_SUMMARY: &str = "secret_in_summary";

/// What the summary seems to carry, each kind once.
pub fn secrets_in(summary: &str) -> Vec<&'static str> {
    let Some(first) = credential_in(summary) else { return Vec::new() };
    let mut out = Vec::new();
    for what in summary.lines().filter_map(credential_in) {
        if !out.contains(&what) {
            out.push(what);
        }
    }
    if out.is_empty() {
        out.push(first);
    }
    out
}

/// After a compaction: the warning for the session when its new summary carries a secret, recorded once.
pub fn check(app: &mut App, input: &Input) -> Option<String> {
    let (uuid, summary) = system::compact_summary(input.transcript_path.as_deref()?)?;
    let found = secrets_in(&summary);
    if found.is_empty() {
        return None;
    }
    mistake::summary_secret(app, input, &uuid, &found);
    Some(format!(
        "loom: this session's compaction summary contains a secret value (it looks like {}). You must not repeat or \
         use it; name where the secret lives (env var, Key Vault entry, file path) instead.",
        found.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_in_a_summary_is_named_by_kind_and_prose_about_secrets_passes() {
        let summary = "## 1. Request\nexport GH=ghp_Zx9Qw8Er7Ty6Ui5Op4As3Df2Gh1Jk0Lz9Xc8\nbearer token in $API_TOKEN";
        assert_eq!(secrets_in(summary), vec!["an access token"]);
        assert!(secrets_in("The DNS key is in the env var DNS_API_TOKEN and Key Vault entry qa-dns.").is_empty());
    }
}
