//! CER-851 proofs: `loom skills audit` over a made-up machine (`common::skill_world`) and a scratch store gives the
//! answers worked out by hand: a skill asked for and not used, one followed by corrections, one no prompt reaches,
//! two that overlap, one worth shipping, and a recorded change compared before and after.

mod common;

use loom::domain::event::ty;
use loom::domain::model::{MistakeKind, Provenance, Source};
use loom::domain::ops;
use loom::search::model::{Kind, NewDoc};
use loom::search::sources::stored_chunks;
use loom::skills::sources::{Loom, Places, gather};
use loom::skills::{Report, Row, audit, record};
use loom::store::search::SearchDb;
use serde_json::json;

use common::skill_world::{PASSWORD, TOKEN, World};
use common::{Env, human, session};

fn mistake(env: &mut Env, at: &str, sid: &str, loaded: &[&str]) {
    let mut m = ops::mistake::draft(MistakeKind::ToolError, Provenance::Observed, at.parse().unwrap());
    m.session_id = Some(sid.into());
    m.loaded = loaded.iter().map(|s| s.to_string()).collect();
    env.as_(&human(), |tx, ctx| ops::mistake::record(tx, ctx, m, None));
}

/// A prompt search indexed for a session whose transcript is gone, as loom labels the owner's (`me`) or not.
fn indexed_prompt(env: &Env, session_id: &str, at: &str, text: &str, actor: Option<&str>) {
    let mut search = SearchDb::open(&env.dir.join("loom.db"), false).unwrap();
    let doc = NewDoc {
        key: format!("prompt:{session_id}:{at}"),
        kind: Kind::Prompt,
        target: format!("/sessions/{session_id}"),
        title: text.into(),
        work_id: None,
        session_id: Some(session_id.into()),
        repo: None,
        actor_id: actor.map(str::to_string),
        at: at.into(),
        chunks: stored_chunks(text),
        refs: Vec::new(),
    };
    search.put(&[doc]).unwrap();
}

/// A session loom knows, run under the Claude account folder `account`.
fn loom_session(env: &mut Env, id: &str, account: &str) {
    env.start_session(id);
    env.as_(&human(), |tx, _| tx.set_session_account(id, account));
}

fn report(name: &str) -> Report {
    let mut env = Env::new(name);
    let world = World::new(&env.dir);
    env.emit(&session("sess-loom"), Source::Hook, |ctx| ctx.event(ty::SKILL_INVOKED).subject("epsilon-ship"));
    // sess-a has a transcript without this call: loom's record of it counts, and it does not answer the ask.
    env.emit(&session("sess-a"), Source::Hook, |ctx| ctx.event(ty::SKILL_INVOKED).subject("alpha-review"));
    mistake(&mut env, "2026-11-02T09:06:00Z", "sess-a", &["skill:beta-polish"]);
    mistake(&mut env, "2026-11-02T09:11:00Z", "sess-a", &["skill:beta-polish"]);
    mistake(&mut env, "2026-11-04T09:01:00Z", "sess-b", &["instructions:AGENTS.md", "skill:beta-polish"]);
    mistake(&mut env, "2026-11-05T09:01:00Z", "sess-c", &[]);
    env.as_(&human(), |tx, ctx| record::record_change(tx, ctx, "beta-polish", "update", "rules rewritten", &[]));
    let (from, to) = (world.claude_dir().join("skills/omega-old"), world.claude_dir().join("skills-archive/omega-old"));
    let files = [from.display().to_string(), to.display().to_string()];
    env.as_(&human(), |tx, ctx| record::record_change(tx, ctx, "omega-old", "archive", "never used", &files));
    let me = env.cfg.me.id.clone();
    let places = Places {
        claude_dirs: vec![world.claude_dir()],
        codex_dir: Some(world.codex_dir()),
        home: world.home.clone(),
        me: Some(me.clone()),
        projects: vec![world.project_dir()],
        project_names: Vec::new(),
    };
    // Before the first recorded invocation an ask can't be judged from loom's record; after it, it can. Only the
    // owner's prompts from an account he chose are read.
    loom_session(&mut env, "sess-loom", ".claude");
    loom_session(&mut env, "sess-other", ".claude-other");
    indexed_prompt(&env, "sess-old", "2026-10-01T09:00:00.000Z", "use the alpha-review skill", Some(&me));
    indexed_prompt(&env, "sess-loom", "2026-11-09T09:00:00.000Z", "now use the alpha-review skill please", Some(&me));
    indexed_prompt(&env, "sess-loom", "2026-11-09T10:00:00.000Z", "use the alpha-review skill again", None);
    indexed_prompt(&env, "sess-other", "2026-11-09T09:00:00.000Z", "use the alpha-review skill", Some(&me));
    // loom's record of a call the transcript holds too is that call, not a second one.
    let t0: loom::clock::Ts = common::T0.parse().unwrap();
    let call: loom::clock::Ts = "2026-11-05T09:00:30Z".parse().unwrap();
    env.clock.advance(std::time::Duration::from_millis((call.unix_ms() - t0.unix_ms()) as u64));
    env.emit(&session("sess-c"), Source::Hook, |ctx| ctx.event(ty::SKILL_INVOKED).subject("epsilon-ship"));
    let search = SearchDb::open(&env.dir.join("loom.db"), true).unwrap();
    let private = vec!["acme-app".to_string()];
    let inputs = env.db_read(|reader| gather(&places, Some(Loom { reader, search: Some(&search) }), None, private));
    audit(&inputs)
}

fn row<'a>(r: &'a Report, id: &str) -> &'a Row {
    r.skills.iter().find(|s| s.id == id).unwrap_or_else(|| panic!("no row {id}"))
}

#[test]
fn finds_every_installed_skill_with_its_origin() {
    let r = report("skills-installed");
    let ids: Vec<&str> = r.skills.iter().map(|s| s.id.as_str()).collect();
    for id in ["alpha-review", "beta-polish", "acme:beta-polish", "quiet-tool", "zeta-local", "epsilon-ship"] {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
    let v = serde_json::to_value(row(&r, "zeta-local")).unwrap();
    assert_eq!(v["origin"], "project");
    assert!(row(&r, "alpha-review").path.starts_with("~/.claude/skills/"), "{}", row(&r, "alpha-review").path);
}

#[test]
fn a_skill_asked_for_and_not_used_is_a_case_with_its_date_and_project() {
    let r = report("skills-asked");
    let alpha = row(&r, "alpha-review");
    assert_eq!(
        (alpha.asked, alpha.asked_not_used, alpha.usage.uses),
        (2, 2, 1),
        "a transcript's ask and the owner's indexed one from his account; the Codex exec prompt, another account's \
         prompt and one not indexed as his are no asks; the one use is loom's record of a call, after the window, and \
         Codex removing its file is no use"
    );
    assert!(alpha.flags.contains(&"asked_not_used"));
    let from_loom =
        r.asked_not_used.iter().find(|a| a.skill == "alpha-review" && a.at.to_string().as_str() > "2026-11-08");
    assert_eq!(from_loom.map(|a| a.words), Some(6), "how long his prompt was, not what it said");
    let case = r.asked_not_used.iter().find(|a| a.skill == "alpha-review" && a.project == "acme-app").unwrap();
    assert_eq!(case.at.to_string()[..10], *"2026-11-02");
    assert_eq!(case.project, "acme-app");
    assert!(case.words > 0);
    let gamma = row(&r, "gamma-motion");
    assert_eq!((gamma.asked, gamma.asked_not_used), (1, 0));
}

#[test]
fn a_skill_followed_by_corrections_and_mistakes_looks_harmful_with_its_cases() {
    let r = report("skills-harm");
    let beta = row(&r, "beta-polish");
    assert_eq!((beta.effects.turns, beta.effects.corrected, beta.effects.reverted), (3, 3, 1));
    assert_eq!(beta.effects.mistakes, 3);
    assert!(beta.effects.looks_harmful && beta.flags.contains(&"looks_harmful"));
    assert_eq!(r.baseline.corrected_rate, 0.273, "3 of 11 judged turns");
    assert_eq!((beta.effects.compared_turns, beta.effects.compared_rate), (4, 0.0), "its sessions' other turns");
    let what: Vec<&str> = beta.effects.cases.iter().map(|c| c.what).collect();
    assert!(
        what.contains(&"correction") && what.contains(&"mistake") && what.contains(&"work thrown away"),
        "{what:?}"
    );
    assert!(beta.effects.cases.iter().any(|c| c.detail == "his next prompt corrected it (7 words)"));
    assert!(!row(&r, "epsilon-ship").effects.looks_harmful);
}

#[test]
fn a_skill_no_prompt_reaches_is_never_triggered() {
    let r = report("skills-never");
    let quiet = row(&r, "quiet-tool");
    assert_eq!((quiet.usage.uses, quiet.reachable_prompts), (0, 0), "a failed Skill call brought nothing in");
    assert!(quiet.flags.contains(&"unused") && quiet.flags.contains(&"never_triggered"));
    assert!(row(&r, "alpha-review").reachable_prompts >= 1, "asked by name");
    assert!(!row(&r, "alpha-review").flags.contains(&"never_triggered"));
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
        (6, 4),
        "5 in transcripts and 1 loom event; loom's record of a transcript's call is not a second use"
    );
    let gamma = row(&r, "gamma-motion");
    assert_eq!(gamma.usage.uses, 2, "the Skill call and Codex reading its SKILL.md");
    assert_eq!(row(&r, "delta-motion").usage.uses, 1);
    assert_eq!(r.read.sessions.get("loom_events"), Some(&1));
    assert_eq!(gamma.usage.months.get("2026-11"), Some(&2));
    assert!(epsilon.tokens > 0 && epsilon.description_chars > 0);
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
    assert_eq!((c.before.uses, c.before.turns, c.before.corrected), (2, 2, 2));
    assert_eq!((c.after.uses, c.after.turns, c.after.corrected), (1, 1, 1));
}

#[test]
fn an_archived_skill_keeps_its_asks_and_uses_in_its_before_and_after() {
    let r = report("skills-archived");
    let c = r.changes.iter().find(|c| c.change.skill == "omega-old").unwrap();
    assert_eq!((c.after.uses, c.after.asked, c.after.asked_not_used), (1, 1, 0), "Codex read it after the ask");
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
