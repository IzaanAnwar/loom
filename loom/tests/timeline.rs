//! An item's Activity reads each stage line from the changes that made it, from the item's events or, when they lack
//! one, from the store.

mod common;

use common::*;
use loom::domain::event::{NewEvent, ty};
use loom::domain::model::*;
use loom::domain::ops::feed::{self, FeedFilter};
use loom::domain::ops::timeline::{self, Entry, Kind};
use loom::store::{EventQuery, Store};
use serde_json::json;

fn sync() -> loom::cli::app::Caller {
    loom::cli::app::Caller { actor_id: Some("service:gh".into()), ..Default::default() }
}

/// A PR opened and merged in one sync: the item moves twice at one instant, which the feed shows as one line.
fn open_and_merge(env: &mut Env, work: &str) {
    let url = "https://github.com/acme/acme-app/pull/7".to_owned();
    let row = Pr {
        url: url.clone(),
        repo: "acme/acme-app".into(),
        number: 7,
        author_id: Some("owner".into()),
        branch: Some("a-1-alerts".into()),
        base: Some("release".into()),
        work_id: Some(work.into()),
        also_work: vec![],
        title: Some("Alerts".into()),
        state: PrState::Merged,
        review: PrReview::None,
        awaiting: PrAwaiting::None,
        review_rounds: 0,
        ci: CiState::Success,
        checks: json!([]),
        head_sha: Some("aaaaaaa0001".into()),
        merge_sha: Some("bbbbbbb0002".into()),
        opened_at: Some(env.now()),
        merged_at: Some(env.now()),
        synced_at: env.now(),
        detail: PrDetail::default(),
    };
    env.as_(&sync(), |tx, _| tx.upsert_pr(&row));
    for kind in [ty::PR_OPENED, ty::PR_MERGED] {
        let event = NewEvent::new(kind, "service:gh", Source::Sync).work(Some(work)).subject(url.as_str());
        env.emit(&sync(), Source::Sync, |_| event.data(json!({"merge_sha": "bbbbbbb0002"})));
    }
}

fn stage_lines(entries: Vec<Entry>) -> Vec<(String, String)> {
    entries.into_iter().filter(|e| e.kind == Kind::Stage).map(|e| (e.title, e.detail.unwrap_or_default())).collect()
}

#[test]
fn a_stage_line_says_where_it_came_from_where_it_went_and_why() {
    let mut env = Env::new("timeline-stage");
    let work = env.work("Alerts");
    env.builder("s1", &work).unwrap();
    env.advance(1);
    open_and_merge(&mut env, &work);
    let (cfg, now) = (env.cfg.clone(), env.now());
    let mut activity = |given_events: bool| {
        env.db
            .read(|r| {
                let ctx = human().resolve(r, &cfg, now, Source::Cli)?;
                let events = r.events(&EventQuery { work_id: Some(work.clone()), ..Default::default() })?;
                let events = if given_events { events } else { vec![] };
                timeline::of_work(r, &ctx, &work, &events, &[])
            })
            .unwrap()
    };
    let from_events = stage_lines(activity(true));
    let titles: Vec<&str> = from_events.iter().map(|(title, _)| title.as_str()).collect();
    assert_eq!(titles, ["Stage: Building → Merged", "Stage: Planned → Building"]);
    assert_eq!(from_events[0].1, "Because the PR merged, by GitHub");
    assert!(from_events[1].1.starts_with("Because a run started, by "), "{}", from_events[1].1);
    assert_eq!(stage_lines(activity(false)), from_events, "the store answers for events the caller lacks");

    let filter = FeedFilter { work: Some(work.clone()), kind: Some("stage".into()), ..Default::default() };
    let lines = env.db_read(|r| feed::lines(r, &human().resolve(r, &cfg, now, Source::Cli)?, &filter));
    let from: Vec<Option<&str>> = lines.iter().map(|line| line.from.as_deref()).collect();
    assert_eq!(from, [Some("building"), Some("planned")], "a stage line keeps where its first change came from");
}
