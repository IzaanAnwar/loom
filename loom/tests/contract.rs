//! The contract other work items build against: every fixture is exactly the JSON its type produces,
//! every fixture file is covered, and the command tree is valid.

use std::collections::BTreeSet;
use std::path::Path;

use clap::CommandFactory;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use loom::cli::Cli;
use loom::domain::input::*;
use loom::domain::model::*;
use loom::error::ErrorBody;

fn round_trip<T: Serialize + DeserializeOwned>(file: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(file);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{file}: {e}"));
    let want: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
    let typed: T = serde_json::from_value(want.clone()).unwrap_or_else(|e| panic!("{file}: {e}"));
    let got = serde_json::to_value(&typed).unwrap();
    if got != want && std::env::var_os("LOOM_BLESS").is_some() {
        std::fs::write(&path, serde_json::to_string_pretty(&got).unwrap() + "\n").unwrap();
        return;
    }
    assert_eq!(got, want, "{file} differs from what its type serializes; LOOM_BLESS=1 rewrites it after checking");
}

macro_rules! fixtures {
    ($($file:literal => $ty:ty),+ $(,)?) => {
        const COVERED: &[&str] = &[$($file),+];
        #[test]
        fn every_fixture_round_trips() {
            $(round_trip::<$ty>($file);)+
        }
    };
}

fixtures! {
    "api/feed.json" => loom::domain::ops::feed::Feed,
    "api/progress.json" => loom::domain::ops::progress::Progress,
    "api/team.json" => loom::domain::ops::progress::Team,
    "cli/work.json" => Work,
    "cli/work-new.json" => WorkCreated,
    "cli/work-show.json" => WorkDetail,
    "cli/work-list.json" => Vec<WorkCard>,
    "cli/work-find.json" => Vec<FindHit>,
    "cli/work-decompose.json" => Decomposition,
    "cli/comment.json" => Comment,
    "cli/run.json" => Run,
    "cli/run-list.json" => Vec<Run>,
    "cli/run-resume.json" => ResumeBrief,
    "cli/next.json" => Next,
    "cli/evidence.json" => Evidence,
    "cli/evidence-list.json" => Vec<Evidence>,
    "cli/mistake.json" => Mistake,
    "cli/mistake-stats.json" => loom::domain::ops::mistake::Stats,
    "cli/mistake-add.json" => loom::domain::ops::mistake::Recorded,
    "cli/mistake-add-repeat.json" => loom::domain::ops::mistake::Recorded,
    "cli/mistake-class.json" => loom::domain::ops::mistake::ClassRow,
    "cli/mistake-classes.json" => Vec<loom::domain::ops::mistake::ClassRow>,
    "cli/mistake-areas.json" => Vec<loom::domain::ops::learning::AreaStat>,
    "cli/finding.json" => Finding,
    "cli/finding-list.json" => Vec<Finding>,
    "cli/finding-resolve.json" => loom::domain::ops::finding::Resolved,
    "cli/flake-list.json" => Vec<Flake>,
    "api/learning.json" => loom::domain::ops::learning::Learning,
    "cli/decision.json" => Decision,
    "cli/decision-task.json" => Decision,
    "api/decision-task.json" => loom::domain::ops::decide::TaskView,
    "cli/decide-list.json" => Vec<Decision>,
    "cli/gate-check.json" => GateCheck,
    "cli/gate-check-merge.json" => GateCheck,
    "cli/train.json" => loom::domain::ops::train::Train,
    "cli/council.json" => Vec<loom::domain::ops::council::Verdict>,
    "cli/coord.json" => loom::domain::ops::coord::Coord,
    "cli/claim-topic.json" => loom::domain::ops::topic::Claimed,
    "cli/reserve-migration.json" => loom::domain::ops::reserve::Reserved,
    "cli/health.json" => loom::domain::health::Verdict,
    "cli/work-decompose-suggest.json" => loom::domain::ops::lanes::Suggestion,
    "cli/decide-conflicts.json" => Vec<loom::domain::ops::decide::Conflict>,
    "cli/lock-list.json" => Vec<Lock>,
    "cli/inbox.json" => Vec<InboxItem>,
    "cli/inbox-ack.json" => InboxAck,
    "cli/inbox-adopt.json" => InboxAdopt,
    "cli/usage-sample.json" => UsageSample,
    "cli/usage-add.json" => RunTokens,
    "cli/usage-count.json" => UsageCount,
    "cli/session-list.json" => Vec<Session>,
    "cli/status.json" => Status,
    "cli/grant.json" => Grant,
    "cli/capacity.json" => Capacity,
    "cli/rebuild.json" => RebuildReport,
    "cli/doctor.json" => Doctor,
    "cli/error-capacity.json" => ErrorBody,
    "cli/error-refused.json" => ErrorBody,
    "api/board.json" => Board,
    "api/events.json" => Vec<Event>,
    "api/work-create-request.json" => WorkCreate,
    "api/work-edit-request.json" => WorkEdit,
    "api/work-edit-clear-request.json" => WorkEdit,
    "api/move-request.json" => MoveRequest,
    "api/comment-request.json" => CommentRequest,
    "api/answer-request.json" => AnswerRequest,
    "api/preview-request.json" => PreviewRequest,
    "api/preview.json" => Preview,
    "api/render-request.json" => RenderRequest,
    "api/render.json" => Vec<RenderedText>,
    "api/error.json" => ErrorBody,
    "cli/brief.json" => loom::domain::ops::briefing::Briefing,
    "cli/msg-list.json" => Vec<loom::domain::ops::msg::Message>,
    "cli/room-who.json" => loom::domain::ops::room::Room,
    "cli/room-near.json" => loom::domain::ops::near::view::Near,
    "cli/room-desk-spots.json" => Vec<loom::domain::ops::near::view::SpotView>,
    "cli/room-search.json" => loom::domain::ops::room::Found,
    "cli/room-digest.json" => loom::domain::ops::room::Digest,
    "cli/work-handoff.json" => loom::domain::ops::handoff::Handoff,
    "cli/session-claims-areas.json" => Vec<loom::domain::ops::area::AreaOwner>,
    "api/planned.json" => loom::domain::ops::plan::Planned,
    "cli/roadmap.json" => loom::domain::ops::roadmap::Roadmap,
    "api/roadmap.json" => loom::domain::ops::roadmap::Roadmap,
    "api/overview.json" => loom::domain::ops::roadmap::Overview,
    "cli/sync-gh.json" => loom::gh::SyncReport,
    "cli/pr-list.json" => Vec<loom::gh::SyncedPr>,
    "cli/release-record.json" => loom::gh::release::ReleaseRecorded,
    "cli/kpi.json" => loom::kpi::KpiReport,
    "cli/work-show-brief.json" => loom::domain::ops::brief::Brief,
    "cli/next-claim.json" => NextClaimed,
    "cli/comment-mirror.json" => Comment,
    "api/thread.json" => Vec<ThreadEntry>,
    "api/directory.json" => loom::domain::ops::directory::Directory,
    "api/views.json" => Vec<loom::domain::ops::views::SavedView>,
    "api/insights.json" => loom::kpi::insights::Insights,
    "api/comment-edit-request.json" => CommentEdit,
    "api/comment-mirror-request.json" => CommentRequest,
}

#[test]
fn the_thread_jsonl_fixture_is_one_entry_per_line() {
    let text =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/cli/work-show-thread.jsonl"))
            .unwrap();
    for line in text.lines() {
        let want: Value = serde_json::from_str(line).unwrap();
        let typed: ThreadEntry = serde_json::from_value(want.clone()).unwrap();
        assert_eq!(serde_json::to_value(&typed).unwrap(), want);
    }
}

#[test]
fn every_json_fixture_is_covered() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut found = BTreeSet::new();
    for dir in ["cli", "api"] {
        for entry in std::fs::read_dir(root.join(dir)).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            if name.ends_with(".json") {
                found.insert(format!("{dir}/{name}"));
            }
        }
    }
    let covered: BTreeSet<String> = COVERED.iter().map(|s| s.to_string()).collect();
    assert_eq!(found, covered);
}

#[test]
fn plan_fixture_parses() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/cli/plan.toml")).unwrap();
    let plan: PlanFile = toml::from_str(&text).unwrap();
    assert_eq!(plan.items.len(), 3);
    assert_eq!(plan.items[1].blocked_by, vec!["core".to_string()]);
    assert_eq!(plan.phases.len(), 1);
    assert_eq!(plan.items[2].plan_kind.as_deref(), Some("checkpoint"));
}

#[test]
fn stream_fixture_carries_an_event() {
    let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/api/stream.txt")).unwrap();
    let data = text.lines().find_map(|l| l.strip_prefix("data: ")).unwrap();
    let ev: Event = serde_json::from_str(data).unwrap();
    assert!(text.contains(&format!("id: {}", ev.seq)));
}

#[test]
fn command_tree_is_valid() {
    Cli::command().debug_assert();
}

#[test]
fn schema_applies_twice() {
    let dir = std::env::temp_dir().join(format!("loom-contract-{}", std::process::id()));
    let path = dir.join("loom.db");
    loom::store::SqliteStore::open(&path).unwrap();
    let db = loom::store::SqliteStore::open(&path).unwrap();
    assert_eq!(db.journal_mode().unwrap(), "wal");
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}
