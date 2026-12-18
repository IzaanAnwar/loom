//! The audit as text for a person: the sections the `audit-skills` skill walks through, longest lists cut (the JSON
//! has every row).

use std::fmt::Write;

use super::turns::Ask;
use super::{Report, Row};

const TOP: usize = 15;
const UNUSED_SHOWN: usize = 40;
const CASES_SHOWN: usize = 5;

fn pct(r: f64) -> String {
    format!("{:.0}%", r * 100.0)
}

fn day(t: &crate::clock::Ts) -> String {
    t.to_string()[..10].to_string()
}

pub fn render(r: &Report) -> String {
    let mut o = String::new();
    read(r, &mut o);
    asked(r, &mut o);
    harmful(r, &mut o);
    unused(r, &mut o);
    overlaps(r, &mut o);
    used(r, &mut o);
    gone(r, &mut o);
    ship(r, &mut o);
    changes(r, &mut o);
    o
}

fn read(r: &Report, o: &mut String) {
    if r.read.from.is_empty() {
        let _ = writeln!(
            o,
            "Read no transcripts: name your Claude account folders and Codex folder in loom.toml [skills] (or pass \
             --claude-dir / --codex-dir); only those are read as yours."
        );
    } else {
        let _ = writeln!(o, "Transcripts from {}.", r.read.from.join(", "));
    }
    let logs: Vec<String> = r.read.sessions.iter().map(|(k, v)| format!("{k} {v}")).collect();
    let span = match (&r.read.first, &r.read.last) {
        (Some(a), Some(b)) => format!(", {} to {}", day(a), day(b)),
        _ => String::new(),
    };
    let total: usize = r.read.sessions.values().sum();
    let _ = writeln!(
        o,
        "Read: {total} sessions ({}), {} prompts, {} invocations, {} mistakes{span}.",
        logs.join(", "),
        r.read.prompts,
        r.read.invocations,
        r.read.mistakes
    );
    let b = &r.baseline;
    let _ = writeln!(
        o,
        "Every turn: the next prompt corrects {}, {} throw work away, median {} tool calls; {} mistakes a session.\n",
        pct(b.corrected_rate),
        pct(b.revert_rate),
        b.median_calls,
        b.mistakes_per_session
    );
}

fn asked(r: &Report, o: &mut String) {
    let mut by_name: std::collections::BTreeMap<&str, Vec<&Ask>> = Default::default();
    for a in &r.asked_not_used {
        by_name.entry(a.skill.as_str()).or_default().push(a);
    }
    let mut names: Vec<(&str, Vec<&Ask>)> = by_name.into_iter().collect();
    names.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(b.0)));
    let _ = writeln!(o, "Asked for and not used ({} times, {} skills)", r.asked_not_used.len(), names.len());
    for (name, asks) in names {
        match r.skills.iter().find(|s| s.id == name) {
            Some(row) => _ = writeln!(o, "  {name}: {} of {} asks", asks.len(), row.asked),
            None => _ = writeln!(o, "  {name} (not installed now): {} asks", asks.len()),
        }
        for a in asks.iter().rev().take(CASES_SHOWN) {
            let before = if a.loaded_before { ", loaded earlier in the session" } else { "" };
            let how = format!("{:?}", a.how).to_lowercase();
            let _ = writeln!(o, "    {} {}: a {}-word prompt ({how}{before})", day(&a.at), a.project, a.words);
        }
    }
    o.push('\n');
}

fn harmful(r: &Report, o: &mut String) {
    let rows: Vec<&Row> = r.skills.iter().filter(|s| s.effects.looks_harmful).collect();
    let _ = writeln!(
        o,
        "Looks harmful: followed by more corrections or mistakes than other turns ({}; correlation, not cause)",
        rows.len()
    );
    for s in rows {
        let e = &s.effects;
        let _ = writeln!(
            o,
            "  {}: the next prompt corrects {} of {} turns ({}) against {} of the other {} turns in the same \
             sessions; {} thrown away after it; {} mistakes, {} a session against {} in the sessions without it",
            s.id,
            e.corrected,
            e.judged,
            pct(e.corrected_rate),
            pct(e.compared_rate),
            e.compared_turns,
            e.reverted,
            e.mistakes,
            e.mistakes_per_session,
            e.mistakes_per_other_session
        );
        for c in &e.cases {
            let _ = writeln!(o, "    {} {} {}: {}", day(&c.at), c.project, c.what, c.detail);
        }
    }
    o.push('\n');
}

fn unused(r: &Report, o: &mut String) {
    let mut rows: Vec<&Row> = r.skills.iter().filter(|s| s.usage.uses == 0).collect();
    rows.sort_by_key(|s| std::cmp::Reverse(s.tokens));
    let tokens: u64 = rows.iter().map(|s| (s.description_chars as u64).div_ceil(super::BYTES_PER_TOKEN)).sum();
    let _ = writeln!(
        o,
        "Never invoked ({} skills; their descriptions add ~{tokens} tokens to the skill lists sessions load)",
        rows.len()
    );
    for s in rows.iter().take(UNUSED_SHOWN) {
        let never = if s.flags.contains(&"never_triggered") { ", no prompt matches its description" } else { "" };
        let _ = writeln!(o, "  {} ({:?}, ~{} tokens{never})", s.id, s.origin, s.tokens);
    }
    if rows.len() > UNUSED_SHOWN {
        let _ = writeln!(o, "  … {} more (--json)", rows.len() - UNUSED_SHOWN);
    }
    o.push('\n');
}

fn overlaps(r: &Report, o: &mut String) {
    let _ = writeln!(o, "Overlaps ({})", r.overlaps.len());
    for v in r.overlaps.iter().take(TOP) {
        let _ = writeln!(
            o,
            "  {} + {}: {} {}, together in {} turns: {}",
            v.a,
            v.b,
            v.why,
            pct(v.share),
            v.together,
            v.shared.join(", ")
        );
    }
    o.push('\n');
}

fn used(r: &Report, o: &mut String) {
    let _ = writeln!(o, "Most used");
    for s in r.skills.iter().filter(|s| s.usage.uses > 0).take(TOP) {
        let projects: Vec<String> = s.usage.projects.iter().map(|(p, n)| format!("{p} {n}")).collect();
        let last = s.usage.last_used.as_ref().map(day).unwrap_or_default();
        let _ = writeln!(
            o,
            "  {}: {} uses in {} sessions, last {last}; ~{} tokens; {}",
            s.id,
            s.usage.uses,
            s.usage.sessions,
            s.tokens,
            projects.join(", ")
        );
    }
    o.push('\n');
}

fn gone(r: &Report, o: &mut String) {
    if r.gone.is_empty() {
        return;
    }
    let _ = writeln!(o, "Invoked but not installed now ({})", r.gone.len());
    for g in &r.gone {
        let last = g.usage.last_used.as_ref().map(day).unwrap_or_default();
        let _ = writeln!(o, "  {}: {} uses, last {last}", g.skill, g.usage.uses);
    }
    o.push('\n');
}

fn ship(r: &Report, o: &mut String) {
    let _ = writeln!(o, "Worth shipping in loom ({})", r.ship.len());
    for c in &r.ship {
        let ok = match (c.licence_allows, c.license.as_str()) {
            (true, _) => "",
            (false, "none found") => " (no licence: confirm who wrote it before shipping)",
            (false, _) => " (its licence is not one loom knows: review it before shipping)",
        };
        let _ = writeln!(
            o,
            "  {}: {} uses in {} sessions, next prompt corrects {}; by {}, licence {}{ok}",
            c.skill,
            c.uses,
            c.sessions,
            pct(c.corrected_rate),
            c.author,
            c.license
        );
        if !c.private.is_empty() {
            let _ = writeln!(o, "    to make settings: {}", c.private.join("; "));
        }
        if !c.needs.is_empty() {
            let _ = writeln!(o, "    needs: {}", c.needs.join(", "));
        }
    }
    o.push('\n');
}

fn changes(r: &Report, o: &mut String) {
    if r.changes.is_empty() {
        return;
    }
    let _ = writeln!(o, "Changes from earlier audits");
    for c in &r.changes {
        let (b, a) = (&c.before, &c.after);
        let _ = writeln!(
            o,
            "  {} {} {} ({}): uses {} -> {}, asked and not used {}/{} -> {}/{}, corrected {}/{} -> {}/{}",
            day(&c.change.at),
            c.change.change,
            c.change.skill,
            c.change.why,
            b.uses,
            a.uses,
            b.asked_not_used,
            b.asked,
            a.asked_not_used,
            a.asked,
            b.corrected,
            b.turns,
            a.corrected,
            a.turns
        );
    }
}
