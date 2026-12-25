//! Asks the owner would have to type: a command to run, a script to paste into a chat. Needs you is buttons only,
//! so these are refused at `decide ask`, and the asker gives a button instead (`--run`, `--apply`). An ask that names
//! a time of day goes stale when that time passes, so it carries `--until`.

/// The programs whose names start a command the owner would run. A `loom …` command in an ask is the agents' (its
/// card moves it out of the owner's words), so it is not here.
const PROGRAMS: [&str; 19] = [
    "sh", "bash", "zsh", "cd", "git", "gh", "az", "aws", "gcloud", "kubectl", "cargo", "npm", "pnpm", "make", "python",
    "python3", "curl", "ssh", "sudo",
];

/// Why `text` asks the owner to type something, or None when it asks for a click.
pub fn owner_types(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    if lower.contains("paste") && (text.contains("! ") || text.contains("!/") || text.contains("`!")) {
        return Some("it asks the owner to paste a script into a chat".into());
    }
    for line in text.lines() {
        if line.trim_start().starts_with("$ ") {
            return Some(format!("it asks the owner to run `{}`", line.trim_start()[2..].trim()));
        }
    }
    for (i, span) in text.split('`').enumerate() {
        if i % 2 == 1 && is_command(span) {
            return Some(format!("it asks the owner to run `{}`", span.trim()));
        }
    }
    None
}

/// A code span that is a command: a program's name with what it does (`git push`, not a bare `git`), or a script to
/// run.
fn is_command(span: &str) -> bool {
    let words: Vec<&str> = span.split_whitespace().collect();
    let first = words.first().copied().unwrap_or_default();
    let program = PROGRAMS.contains(&first) && words.len() > 1;
    program || first.starts_with("./") || (first.ends_with(".sh") && first.contains('/'))
}

/// Why `decide ask` refuses an ask the owner would have to type.
pub fn typed_refusal(why: &str) -> String {
    format!(
        "the owner never types commands or pastes scripts ({why}). Give him a button instead: `--run <script>` for a \
         script loom runs under his Touch ID, `--apply <key>=<value>` for a loom setting, `--pr <PR>` for a merge; \
         or do it yourself"
    )
}

/// The time of day `text` names ("at 10:00", "by 6 pm"), when it names one.
pub fn clock_time(text: &str) -> Option<String> {
    let words: Vec<String> = text
        .split(|c: char| c.is_whitespace() || ",;()".contains(c))
        .map(|w| w.trim_matches(|c: char| ".!?\"'".contains(c)).to_lowercase())
        .collect();
    for (i, w) in words.iter().enumerate() {
        if let Some((h, m)) = w.split_once(':')
            && is_hour(h)
            && m.len() == 2
            && m.chars().all(|c| c.is_ascii_digit())
            && m.parse::<u32>().is_ok_and(|m| m < 60)
        {
            return Some(w.clone());
        }
        let meridiem = |s: &str| s == "am" || s == "pm" || s == "a.m" || s == "p.m";
        if let Some(h) = w.strip_suffix("am").or_else(|| w.strip_suffix("pm"))
            && is_hour(h)
        {
            return Some(w.clone());
        }
        if is_hour(w) && words.get(i + 1).is_some_and(|n| meridiem(n)) {
            return Some(format!("{w} {}", words[i + 1]));
        }
    }
    None
}

fn is_hour(h: &str) -> bool {
    !h.is_empty() && h.len() <= 2 && h.chars().all(|c| c.is_ascii_digit()) && h.parse::<u32>().is_ok_and(|h| h < 24)
}

/// Why `decide ask` refuses an ask that names a time of day without `--until`.
pub fn until_refusal(time: &str) -> String {
    format!(
        "it names a time of day ({time}): add `--until <time>` so Needs you closes it once that time has passed, \
         instead of showing a stale ask"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_and_pasted_scripts_are_typing() {
        let typed = [
            "Please paste this in the chat: ! /Users/me/.wip/docs-cloudflare.sh switch",
            "Push it yourself: `git push origin main`",
            "Run `./deploy.sh prod` when ready",
            "In Cloud Shell:\n$ az login",
        ];
        for t in typed {
            assert!(owner_types(t).is_some(), "{t}");
        }
        let plain = [
            "Approve the release of `mon.v0.1.9`?",
            "Keep `config.toml` as it is?",
            "Which name: cache or store?",
            "Keep the `git` history as it is?",
        ];
        for t in plain {
            assert!(owner_types(t).is_none(), "{t}");
        }
    }

    #[test]
    fn a_time_of_day_is_found() {
        for (t, want) in [("release at 10:00 after QA", "10:00"), ("by 6 pm today", "6 pm"), ("call at 9am", "9am")] {
            assert_eq!(clock_time(t).as_deref(), Some(want), "{t}");
        }
        for t in ["release v1.2 now", "ratio 3:2 of builders", "D-12 and app#41", "in 10 minutes"] {
            assert!(clock_time(t).is_none(), "{t}");
        }
    }
}
