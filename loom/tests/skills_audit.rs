//! LOOM-851 proofs: `loom skills audit` over a made-up machine (`common::skill_world`) and a scratch store gives the
//! answers worked out by hand: a skill asked for and not used, one with more mistakes recorded than the sessions
//! that could have loaded it and did not, one never used, two that overlap, one worth shipping, and recorded changes
//! compared before and after.

mod common;

use loom::clock::{Clock, Ts};
use loom::domain::event::ty;
use loom::domain::model::{MistakeKind, Provenance, Source};
use loom::domain::ops;
use loom::skills::sources::{Places, gather};
use loom::skills::{Report, Row, audit, record};
use serde_json::json;

use common::skill_world::{PASSWORD, TOKEN, World, call_id};
use common::{Env, human, session};

fn mistake(env: &mut Env, at: &str, sid: &str, loaded: &[&str]) {
    let mut m = ops::mistake::draft(MistakeKind::ToolError, Provenance::Observed, at.parse().unwrap());
    m.session_id = Some(sid.into());
    m.loaded = loaded.iter().map(|s| s.to_string()).collect();
    env.as_(&human(), |tx, ctx| ops::mistake::record(tx, ctx, m, None));
}

/// A `skill.invoked` event as the hook writes it, with the call's tool-use id when it has one.
fn invoked(env: &mut Env, sid: &str, skill: &str, call: Option<&str>) {
    let data = call.map_or_else(|| json!({}), |c| json!({record::CALL_KEY: c}));
    env.emit(&session(sid), Source::Hook, |ctx| ctx.event(ty::SKILL_INVOKED).subject(skill).data(data));
}

fn at(env: &Env, when: &str) {
    let to: Ts = when.parse().unwrap();
    let now = env.clock.now();
    env.clock.advance(std::time::Duration::from_millis((to.unix_ms() - now.unix_ms()) as u64));
}

fn archived(env: &mut Env, skill: &str, (from, to): (std::path::PathBuf, std::path::PathBuf)) {
    let files = [from.display().to_string(), to.display().to_string()];
    env.as_(&human(), |tx, ctx| record::record_change(tx, ctx, skill, "archive", "never used", &files));
}

fn report(name: &str) -> Report {
    let mut env = Env::new(name);
    let world = World::new(&env.dir);
    world.linked_transcripts();
    // A call the transcript lacks counts; one it holds is that call; one without an id, or for a session no chosen
    // transcript holds, is left out.
    invoked(&mut env, "sess-a", "alpha-review", Some("toolu-hook-only-a"));
    invoked(&mut env, "sess-c", "epsilon-ship", Some(&call_id("2026-11-05T09:00:10Z")));
    invoked(&mut env, "sess-b", "alpha-review", None);
    invoked(&mut env, "sess-loom", "epsilon-ship", Some("toolu-elsewhere"));
    mistake(&mut env, "2026-11-02T09:06:00Z", "sess-a", &["skill:beta-polish"]);
    mistake(&mut env, "2026-11-02T09:11:00Z", "sess-a", &["skill:beta-polish"]);
    mistake(&mut env, "2026-11-04T09:01:00Z", "sess-b", &["instructions:AGENTS.md", "skill:beta-polish"]);
    mistake(&mut env, "2026-11-05T09:01:00Z", "sess-c", &[]);
    mistake(&mut env, "2026-11-05T09:01:00Z", "sess-gone", &["skill:beta-polish"]);
    env.as_(&human(), |tx, ctx| record::record_change(tx, ctx, "beta-polish", "update", "rules rewritten", &[]));
    // A different call of the same skill, 30 seconds after one the transcript holds: two uses.
    at(&env, "2026-11-06T09:00:40Z");
    invoked(&mut env, "sess-d", "epsilon-ship", Some("toolu-hook-only-d"));
    at(&env, "2026-11-09T09:00:00Z");
    archived(&mut env, "omega-old", world.omega_old());
    archived(&mut env, "renamed-tool", world.renamed_folder());
    let places = Places {
        claude_dirs: vec![world.claude_dir()],
        codex_dir: Some(world.codex_dir()),
        home: world.home.clone(),
        projects: vec![world.project_dir()],
        project_names: Vec::new(),
    };
    let private = vec!["acme-app".to_string()];
    let inputs = env.db_read(|reader| gather(&places, Some(reader), None, private));
    audit(&inputs)
}

fn row<'a>(r: &'a Report, id: &str) -> &'a Row {
    r.skills.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no row {id}"))
}

#[test]
fn finds_every_installed_skill_with_its_origin() {
    let r = report("skills-installed");
    let ids: Vec<&str> = r.skills.iter().map(|s| s.id.as_str()).collect();
    for id in
        ["alpha-review", "beta-polish", "acme:beta-polish", "quiet-tool", "zeta-local", "epsilon-ship", "renamed-tool"]
    {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
    let v = serde_json::to_value(row(&r, "zeta-local")).unwrap();
    assert_eq!(v["origin"], "project");
    let alpha = &row(&r, "alpha-review").path;
    assert!(std::path::Path::new(alpha).starts_with("~/.claude/skills"), "{alpha}");
}

#[test]
fn a_skill_asked_for_and_not_used_is_a_case_with_its_date_and_project() {
    let r = report("skills-asked");
    let alpha = row(&r, "alpha-review");
    assert_eq!(
        (alpha.asked, alpha.asked_not_used, alpha.usage.uses),
        (1, 1, 1),
        "the transcript's ask; the Codex exec prompt is no ask; the one use is loom's record of a call the transcript \
         lacks, after the window; Codex removing its file, and an event without a call id, are no uses"
    );
    assert!(alpha.flags.contains(&"asked_not_used"));
    let case = r.asked_not_used.iter().find(|a| a.skill == "alpha-review").unwrap();
    assert_eq!(case.at.to_string()[..10], *"2026-11-02");
    assert!(case.project == "acme-app" && case.words > 0, "how long his prompt was, not what it said");
    let gamma = row(&r, "gamma-motion");
    assert_eq!((gamma.asked, gamma.asked_not_used), (1, 0));
}

#[test]
fn a_skill_with_more_mistakes_loaded_than_the_sessions_without_it_looks_harmful() {
    let r = report("skills-harm");
    let beta = &row(&r, "beta-polish").effects;
    assert_eq!(
        (beta.sessions_with, beta.mistakes, beta.sessions_without, beta.mistakes_without),
        (2, 3, 5, 1),
        "its two sessions' three mistakes against the one in its account's five other sessions; the Codex sessions \
         could not load it, and a session not read counts for neither"
    );
    assert!(beta.looks_harmful && row(&r, "beta-polish").flags.contains(&"looks_harmful"));
    assert_eq!((r.baseline.sessions, r.baseline.mistakes), (9, 4));
    let cases: Vec<&str> = beta.cases.iter().map(|c| c.kind.as_str()).collect();
    assert_eq!(cases, ["tool_error"; 3]);
    assert!(!row(&r, "epsilon-ship").effects.looks_harmful);
}

#[test]
fn a_skill_that_never_came_in_is_unused_and_nothing_is_guessed_about_why() {
    let r = report("skills-unused");
    let quiet = row(&r, "quiet-tool");
    assert_eq!(
        quiet.usage.uses, 0,
        "a failed Skill call brought nothing in, and a transcript behind a link is not read"
    );
    assert_eq!(quiet.flags, ["unused"]);
    let json = serde_json::to_string(&r).unwrap();
    assert!(!json.contains("reachable_prompts") && !json.contains("never_triggered"), "no word-match guess");
}

#[test]
fn skills_that_trigger_on_the_same_words_or_share_a_name_overlap() {
    let r = report("skills-overlap");
    let pair = |a: &str, b: &str| r.overlaps.iter().find(|o| (o.a == a && o.b == b) || (o.a == b && o.b == a));
    let motion = pair("gamma-motion", "delta-motion").expect("gamma and delta overlap");
    assert_eq!(motion.why, "description");
    assert!(motion.shared.contains(&"easing".to_string()), "{:?}", motion.shared);
    assert_eq!(motion.together, 1, "a subagent's call joins its parent's turn");
    assert_eq!(pair("beta-polish", "acme:beta-polish").map(|o| o.why), Some("same_name"));
    assert!(pair("alpha-review", "quiet-tool").is_none());
}

#[test]
fn uses_come_from_transcripts_codex_and_loom_events_once_each() {
    let r = report("skills-usage");
    let epsilon = row(&r, "epsilon-ship");
    assert_eq!(
        (epsilon.usage.uses, epsilon.usage.sessions),
        (6, 3),
        "5 in transcripts and 1 hook-only call; loom's record of a transcript's call is not a second use"
    );
    let gamma = row(&r, "gamma-motion");
    assert_eq!(gamma.usage.uses, 2, "the Skill call, and Codex reading its SKILL.md with its text in the output");
    assert_eq!(row(&r, "delta-motion").usage.uses, 1, "a read sent to /dev/null brought nothing in");
    assert_eq!(r.read.sessions.get("claude"), Some(&7), "the linked transcript folder is not read");
    assert_eq!(gamma.usage.months.get("2026-11"), Some(&2));
    assert!(epsilon.tokens > 0 && epsilon.description_chars > 0);
}

#[test]
fn a_read_of_a_folder_since_archived_counts_for_the_skill_it_held_then() {
    let r = report("skills-renamed");
    assert_eq!(row(&r, "renamed-tool").usage.uses, 1, "its old folder, read before the archive, is still its own");
}

#[test]
fn a_busy_helpful_skill_is_a_ship_candidate_with_what_must_become_a_setting() {
    let r = report("skills-ship");
    let c = r.ship.iter().find(|c| c.skill == "epsilon-ship").expect("epsilon-ship is a candidate");
    assert!(!c.licence_allows && c.license == "none found", "no licence: the owner confirms who wrote it");
    assert_eq!(c.needs, ["codex", "gh"]);
    assert!(c.private.iter().any(|p| p.contains("/Users/ada/notes.md")), "{:?}", c.private);
    assert!(c.private.iter().any(|p| p.contains("ada@acme.test")), "{:?}", c.private);
    assert!(r.ship.iter().all(|c| c.skill != "beta-polish"), "harmful skills are not offered");
}

#[test]
fn a_recorded_change_is_compared_before_and_after() {
    let r = report("skills-change");
    let c = r.changes.iter().find(|c| c.change.skill == "beta-polish").unwrap();
    assert_eq!(c.change.change, "update");
    assert_eq!((c.before.uses, c.before.mistakes), (2, 2));
    assert_eq!((c.after.uses, c.after.mistakes), (1, 1));
}

#[test]
fn an_archived_skill_keeps_its_asks_and_uses_in_its_before_and_after() {
    let r = report("skills-archived");
    let c = r.changes.iter().find(|c| c.change.skill == "omega-old").unwrap();
    let (before, after) = (&c.before, &c.after);
    assert_eq!((before.uses, before.asked, before.asked_not_used), (1, 1, 0), "Codex read it after the ask");
    assert_eq!((after.uses, after.asked), (0, 0), "gone from its folder since");
    assert!(r.gone.iter().any(|g| g.skill == "omega-old"));
}

#[test]
fn the_report_holds_no_secret_and_no_home_path() {
    let r = report("skills-private");
    let text = serde_json::to_string(&r).unwrap();
    assert!(!text.contains("ghp_abc123XYZ"), "a token from a prompt reached the report");
    assert!(!text.contains(TOKEN), "a token named as a skill or a project folder reached the report");
    assert!(!loom::skills::text::render(&r).contains(TOKEN));
    let home = json!(std::env::temp_dir().display().to_string()).to_string();
    assert!(!text.contains(home.trim_matches('"')), "a full home path reached the report");
    assert!(!loom::skills::text::render(&r).contains("ghp_abc123XYZ"));
    let gone: Vec<&str> = r.gone.iter().map(|g| g.skill.as_str()).collect();
    assert!(gone.contains(&"(not installed)"), "{gone:?}");
    for word in [PASSWORD, "orchid", "outside"] {
        assert!(!text.contains(word), "{word} reached the JSON");
        assert!(!loom::skills::text::render(&r).contains(word), "{word} reached the text");
    }
}

#[test]
fn skills_are_read_only_from_configured_folders_never_from_a_logged_cwd() {
    let r = report("skills-roots");
    assert!(r.skills.iter().all(|s| s.id != "leak"), "a session's cwd became a place to read skills");
    assert!(r.skills.iter().any(|s| s.id == "zeta-local"), "the configured project's skills are read");
}
