//! Full throttle's reach over the organisations of the owner's logins, and the notices sessions get.

mod common;

use common::*;
use loom::domain::model::*;
use loom::domain::ops;
use loom::store::Store;
use serde_json::json;

const PR: &str = "https://github.com/acme/acme-app/pull/7";

fn pr() -> Pr {
    Pr {
        also_work: vec![],
        url: PR.into(),
        repo: "acme/acme-app".into(),
        number: 7,
        author_id: None,
        branch: Some("invoices".into()),
        base: Some("main".into()),
        work_id: None,
        title: Some("Invoices".into()),
        state: PrState::Open,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Pending,
        checks: json!([]),
        head_sha: None,
        merge_sha: None,
        opened_at: None,
        merged_at: None,
        synced_at: T0.parse().unwrap(),
        detail: PrDetail::default(),
    }
}

fn own_logins(env: &mut Env, logins: &str) {
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, ops::throttle::OWN_LOGINS, Some(logins), None));
}

/// What GitHub said of `login`'s organisations, kept as a refresh keeps it.
fn memberships(env: &mut Env, login: &str, orgs: &[&str]) {
    let read: Vec<(String, Result<Vec<String>, String>)> =
        vec![(login.to_string(), Ok(orgs.iter().map(|o| o.to_string()).collect()))];
    env.as_(&human(), |tx, ctx| ops::throttle::record_memberships(tx, ctx.now, &read));
}

fn covers(env: &mut Env) -> bool {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| ops::throttle::covers(r, &cfg, &pr(), now)).unwrap()
}

fn reach(env: &mut Env) -> ops::throttle::Reach {
    let (cfg, now) = (env.cfg.clone(), env.now());
    env.db.read(|r| ops::throttle::reach(r, &cfg, ops::throttle::active(r, now)?.as_ref())).unwrap()
}

/// Full throttle covers an organisation's repo through a login's membership, never an organisation the owner turned
/// off, and the organisations it covers are fixed when it is turned on.
#[test]
fn full_throttle_covers_the_organisations_of_the_owners_logins() {
    let mut env = Env::new("throttle-orgs");
    own_logins(&mut env, "owner-login");
    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    assert!(!covers(&mut env), "no membership known: an organisation's repo stays the owner's");

    memberships(&mut env, "owner-login", &["acme", "widgets"]);
    assert!(!covers(&mut env), "a membership read after turn-on waits for the next turn-on");
    let pending = reach(&mut env).pending_orgs;
    assert_eq!(pending, Some(vec!["acme".to_string(), "widgets".to_string()]));

    let t = env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    assert_eq!(t.orgs, ["acme", "widgets"]);
    assert!(covers(&mut env), "covered through the login's membership");
    let now = reach(&mut env);
    assert_eq!((now.orgs.len(), now.misses.is_empty(), now.pending_orgs), (2, true, None));

    let skip = ops::throttle::SKIP_ORGS;
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, skip, Some("ACME"), None));
    assert!(!covers(&mut env), "an organisation turned off is never covered, at once");
    let shown = reach(&mut env).memberships;
    let switches: Vec<(&str, bool)> = shown[0].orgs.iter().map(|o| (o.name.as_str(), o.on)).collect();
    assert_eq!((shown[0].login.as_str(), switches), ("owner-login", vec![("acme", false), ("widgets", true)]));
    let terms = env.as_(&human(), |tx, ctx| ops::throttle::terms(&*tx, ctx, None));
    assert_eq!(terms.orgs, ["widgets"], "nor when turned on again");
    let words = ops::throttle::words(terms.until, &terms.owners, &terms.orgs);
    assert!(words.contains("repos under owner-login and the organisation widgets"), "{words}");
}

/// A failed read keeps the organisations read before; a login read within the hour is not read again.
#[test]
fn a_failed_read_keeps_the_organisations_read_before() {
    let mut env = Env::new("throttle-orgs-stale");
    own_logins(&mut env, "owner-login, second");
    memberships(&mut env, "owner-login", &["acme"]);
    let stale = |env: &mut Env| {
        let (cfg, now) = (env.cfg.clone(), env.now());
        env.db.read(|r| ops::throttle::stale_logins(r, &cfg, now)).unwrap()
    };
    assert_eq!(stale(&mut env), ["second"]);
    env.advance(61);
    assert_eq!(stale(&mut env), ["owner-login", "second"]);
    let failed: Vec<(String, Result<Vec<String>, String>)> =
        vec![("owner-login".to_string(), Err("gh api user/orgs: HTTP 502".to_string()))];
    env.as_(&human(), |tx, ctx| ops::throttle::record_memberships(tx, ctx.now, &failed));
    let shown = reach(&mut env).memberships;
    assert_eq!((shown[0].orgs[0].name.as_str(), shown[0].error.is_some()), ("acme", true));
    assert_eq!(stale(&mut env), ["second"], "a failure waits the hour too");
}

/// Turning full throttle on or off tells each live session working in a covered repo, once; others hear nothing.
#[test]
fn full_throttle_tells_the_sessions_in_the_repos_it_covers() {
    let mut env = Env::new("throttle-notice");
    own_logins(&mut env, "owner-login");
    memberships(&mut env, "owner-login", &["acme"]);
    let w = env.work("Invoices");
    env.start_session("s1");
    env.builder("s1", &w).unwrap();
    env.start_session("s2");
    let heard = |env: &mut Env, sid: &str| {
        let now = env.now();
        env.db.read(|r| ops::msg::list(r, now, sid, true)).unwrap().into_iter().map(|m| m.text).collect::<Vec<_>>()
    };

    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    let s1 = heard(&mut env, "s1");
    assert_eq!(s1.len(), 1, "{s1:?}");
    assert!(s1[0].starts_with("Full throttle is on until ") && s1[0].contains(" in repos under owner-login and acme:"));
    assert!(s1[0].ends_with("prod, money, secrets and critical acts still wait."), "{}", s1[0]);
    assert!(heard(&mut env, "s2").is_empty(), "a session in no covered repo hears nothing");

    env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, None));
    assert_eq!(heard(&mut env, "s1").len(), 1, "moving its end alone is no news");
    env.as_(&human(), |tx, ctx| ops::throttle::off(tx, ctx));
    assert_eq!(heard(&mut env, "s1").last().map(String::as_str), Some(ops::throttle::OFF_NOTICE));
    assert!(heard(&mut env, "s2").is_empty());
}

/// The standing line says the end by the owner's clock and where it applies.
#[test]
fn the_standing_line_says_the_end_in_local_time() {
    let mut env = Env::new("throttle-line");
    env.cfg.today.utc_offset_minutes = Some(330);
    own_logins(&mut env, "owner-login");
    let until = "2026-11-03T12:00:00Z".parse().unwrap();
    let t = env.as_(&human(), |tx, ctx| ops::throttle::on(tx, ctx, Some(until)));
    let line = ops::throttle::line(&env.cfg, &t);
    assert!(
        line.starts_with("Full throttle is on until 3 Nov 17:30 in repos under owner-login: merge your own"),
        "{line}"
    );
}

/// The first-principles switch's turn-on time is its last change from off to on.
#[test]
fn the_switch_s_turn_on_time_is_its_last_change_from_off() {
    let mut env = Env::new("throttle-switch-time");
    let key = ops::principles::FIRST_PRINCIPLES;
    let at = |env: &mut Env| env.db.read(|r| ops::settings::turned_on_at(r, key)).unwrap();
    assert_eq!(at(&mut env), None);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    let first = env.now();
    env.advance(5);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    assert_eq!(at(&mut env), Some(first), "set on again while on: still the first turn-on");
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("off"), None));
    env.advance(5);
    env.as_(&human(), |tx, ctx| ops::settings::set(tx, ctx, key, Some("on"), None));
    assert_eq!(at(&mut env), Some(env.now()));
}
