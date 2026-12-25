//! Asks the owner would have to type: a command to run, a script to paste into a chat. Needs you is buttons only,
//! so these are refused at `decide ask`, and the asker gives a button instead (`--run`, `--apply`). An ask that names
//! a time of day goes stale when that time passes, so it carries `--until`.

/// The programs whose names start a command the owner would run. A `loom …` command in an ask is the agents' (its
/// card moves it out of the owner's words), so it is not here.
const PROGRAMS: [&str; 35] = [
    "sh",
    "bash",
    "zsh",
    "cd",
    "git",
    "gh",
    "az",
    "aws",
    "gcloud",
    "kubectl",
    "cargo",
    "npm",
    "pnpm",
    "npx",
    "yarn",
    "node",
    "make",
    "python",
    "python3",
    "pip",
    "pip3",
    "curl",
    "ssh",
    "sudo",
    "docker",
    "brew",
    "terraform",
    "security",
    "osascript",
    "defaults",
    "launchctl",
    "open",
    "chmod",
    "rm",
    "cp",
];

/// Words that turn a sentence to the owner: he is to run, type or paste something.
const TO_OWNER: [&str; 16] = [
    "yourself",
    "you run",
    "you to run",
    "you need to",
    "you'll need to",
    "you can run",
    "could you",
    "can you",
    "would you",
    "please",
    "in your terminal",
    "in a terminal",
    "in the terminal",
    "in cloud shell",
    "on your mac",
    "your shell",
];

/// Verbs that, opening a sentence, tell the owner to do it.
const ORDERS: [&str; 9] = ["run", "type", "execute", "paste", "enter", "copy", "push", "install", "open"];

/// Words that start a sentence on the way to its verb ("Then run …").
const LEADS: [&str; 7] = ["then", "now", "next", "first", "just", "and", "so"];

/// Words that make a sentence the agent's own: it asks leave to run something itself.
const ASKS_LEAVE: [&str; 14] = [
    "may i ",
    "can i ",
    "shall i ",
    "should i ",
    "i will ",
    "i'll ",
    "i'd ",
    "let me ",
    "should we ",
    "shall we ",
    "can we ",
    "may we ",
    "we will ",
    "we'll ",
];

/// Why `text` asks the owner to type something, or None when it asks for a click. Only a sentence that tells the
/// owner to run, type or paste counts; one asking leave for the agent to run something ("May I run `./deploy.sh`?")
/// or asking about a command ("Should CI use `cargo nextest`?") is a question.
pub fn owner_types(text: &str) -> Option<String> {
    if let Some(bang) = pasted_bang(text) {
        return Some(format!("it asks the owner to paste `{bang}` into a chat"));
    }
    for line in text.lines() {
        if let Some(cmd) = line.trim_start().strip_prefix("$ ") {
            return Some(format!("it asks the owner to run `{}`", cmd.trim()));
        }
    }
    for sentence in sentences(&unfenced(text)) {
        let lower = sentence.to_lowercase();
        if ASKS_LEAVE.iter().any(|w| lower.contains(w)) || !to_owner(&lower) {
            continue;
        }
        if let Some(cmd) = command_in(&sentence) {
            return Some(format!("it asks the owner to run `{cmd}`"));
        }
    }
    None
}

/// A `! command` the text asks the owner to paste: "paste" with a bang at a line's start, after a colon or in a
/// code span ("Don't paste secrets! Use the vault" has none).
fn pasted_bang(text: &str) -> Option<String> {
    if !text.to_lowercase().contains("paste") {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).map(|j| chars[j]);
        let starts =
            before.is_none_or(|b| b == '\n' || b == '`') || (before == Some(' ') && i >= 2 && chars[i - 2] == ':');
        if *c == '!' && starts {
            let rest: String = chars[i + 1..].iter().take_while(|c| **c != '\n' && **c != '`').collect();
            if !rest.trim().is_empty() {
                return Some(format!("!{}", rest.trim_end()));
            }
        }
    }
    None
}

/// The text with each fenced block's lines as code spans after the sentence that leads into it.
fn unfenced(text: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            inside = !inside;
            continue;
        }
        match inside {
            true if !line.trim().is_empty() => out.push_str(&format!(" `{}`", line.trim())),
            true => {}
            false => {
                out.push('\n');
                out.push_str(line);
            }
        }
    }
    out
}

/// The sentences of `text`: split at line ends and at ". ", "? " and "! " outside code spans.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut code = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '`' {
            code = !code;
        }
        let ends = c == '\n' || (!code && ".?!".contains(c) && chars.peek().is_none_or(|n| n.is_whitespace()));
        cur.push(c);
        if ends {
            out.push(std::mem::take(&mut cur));
            code = false;
        }
    }
    out.push(cur);
    out.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
}

/// Whether a lower-cased sentence speaks to the owner: one of its clauses opens with an order ("Once QA passes,
/// run …"), or it says "yourself", "could you", "please".
fn to_owner(lower: &str) -> bool {
    if TO_OWNER.iter().any(|w| lower.contains(w)) {
        return true;
    }
    lower.split([',', ':', ';']).any(|clause| {
        let verb = clause.split_whitespace().find(|w| !LEADS.contains(w)).unwrap_or_default();
        ORDERS.contains(&verb)
    })
}

/// The command a sentence names: a code span that is one, or the words after "run" when they start one.
fn command_in(sentence: &str) -> Option<String> {
    for (i, span) in sentence.split('`').enumerate() {
        if i % 2 == 1 && is_command(span) {
            return Some(span.trim().to_string());
        }
    }
    let words: Vec<&str> = sentence.split_whitespace().collect();
    for (i, w) in words.iter().enumerate() {
        let w = w.to_lowercase();
        if ORDERS.contains(&w.trim_matches(|c: char| !c.is_alphanumeric())) && i + 1 < words.len() {
            let rest = words[i + 1..].join(" ");
            let rest = rest.trim_end_matches(|c: char| ".?!".contains(c));
            if is_command(rest) {
                return Some(rest.to_string());
            }
        }
    }
    None
}

/// A code span that is a command: a program's name with what it does (`git push`, not a bare `git`), a program by
/// its full path, or a script to run.
fn is_command(span: &str) -> bool {
    let words: Vec<&str> = span.split_whitespace().collect();
    let first = words.first().copied().unwrap_or_default();
    let name = first.rsplit('/').next().unwrap_or_default();
    let program = PROGRAMS.contains(&name) && words.len() > 1 && (first == name || first.starts_with('/'));
    program || first.starts_with("./") || first.starts_with("~/") || (first.ends_with(".sh") && first.contains('/'))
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
    fn orders_to_type_or_paste_are_refused() {
        let typed = [
            "Please paste this in the chat: ! /Users/me/.wip/docs-cloudflare.sh switch",
            "Push it yourself: `git push origin main`",
            "Run `./deploy.sh prod` when ready",
            "In Cloud Shell:\n$ az login",
            "run git push origin main",
            "Then run `/usr/bin/git push` to finish.",
            "Could you start the stack with `docker compose up`?",
            "Run this in your terminal:\n```\nbrew install jq\n```",
            "Once QA passes, run `terraform apply -auto-approve`.",
        ];
        for t in typed {
            assert!(owner_types(t).is_some(), "{t}");
        }
    }

    #[test]
    fn questions_about_commands_and_asking_leave_are_not() {
        let plain = [
            "May I run `./deploy.sh prod`?",
            "May I run `make deploy`?",
            "Should CI use `cargo test --release` or `cargo nextest`?",
            "Don't paste secrets! Use the vault",
            "Approve the release of `mon.v0.1.9`?",
            "Keep `config.toml` as it is?",
            "Which name: cache or store?",
            "Keep the `git` history as it is?",
            "I'll run `git push origin main` once you approve.",
            "Shall I run this?\n```\n./deploy.sh prod\n```",
        ];
        for t in plain {
            assert!(owner_types(t).is_none(), "{t}: {:?}", owner_types(t));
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
