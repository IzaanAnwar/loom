use loom::contract::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeSet;

fn round_trip<T: DeserializeOwned + Serialize>(fixture: &str) -> T {
    let expected: Value = serde_json::from_str(fixture).unwrap();
    let value = serde_json::from_value::<T>(expected.clone()).unwrap();
    assert_eq!(serde_json::to_value(&value).unwrap(), expected);
    value
}

#[test]
fn desktop_contract_fixtures_round_trip() {
    macro_rules! fixture {
        ($name:literal, $ty:ty) => {
            round_trip::<$ty>(include_str!(concat!("../fixtures/contract/", $name, ".json")))
        };
    }
    let item = fixture!("shared-item", SharedItem);
    let link = fixture!("agent-link", AgentItemLink);
    assert_eq!(link.shared_id, item.id);
    assert!("ENG-42".parse::<SharedId>().is_err());
    assert!("SHARED-42".parse::<SharedId>().is_err());
    assert_eq!(fixture!("operations", Vec<Operation>), Operation::ALL);
    fixture!("frames", Vec<Frame>);
    fixture!("changes-args", ChangesArgs);
    fixture!("changes-page", ChangesPage);
    fixture!("item-args", ItemArgs);
    fixture!("work-since-args", WorkSinceArgs);
    let since = fixture!("work-since", loom::domain::ops::moved_since::SinceLooked);
    let waiting = since.stuck.iter().find(|stuck| stuck.on.is_some()).unwrap();
    assert!(since.stuck.iter().any(|stuck| Some(&stuck.id) == waiting.on.as_ref()), "it waits on a stuck item");
    fixture!("agent-list", AgentListArgs);
    let linking = fixture!("agent-link-args", AgentLinkArgs);
    assert_eq!((linking.id.as_str(), linking.shared), (link.local_id.as_str(), link.shared_id));
    fixture!("teammates", Vec<Teammate>);
    fixture!("decision-answer", DecisionAnswerArgs);
    fixture!("setting", SettingArgs);
    fixture!("shared-draft", SharedDraft);
    fixture!("shared-order", SharedOrder);
    let jira = fixture!("shared-jira", SharedJira);
    assert_eq!((jira.story, jira.key, jira.expect_key), (Some(true), Some(None), None), "null unlinks; left out leaves");
    let edit = fixture!("shared-edit", SharedEdit);
    assert_eq!((edit.assignee, edit.body.is_none()), (Some(None), true), "null clears; left out leaves");
    assert_eq!(item.repo.as_deref(), Some("acme/app"));
    assert!(item.archived_at.is_some());
    fixture!("shared-comment", SharedCommentArgs);
    fixture!("shared-archive", SharedArchive);
    fixture!("agent-order", AgentOrder);
    fixture!("agent-edit", AgentEdit);
    fixture!("spaces", Vec<Space>);
    fixture!("repo-pick", RepoPickArgs);
    fixture!("github-status", GithubStatus);
    fixture!("github-repo", GithubRepo);
    let row = fixture!("decision-row", DecisionRow);
    let words = loom::domain::ops::decide::answered_words(&row.decision, "owner", None);
    assert_eq!(row.answered_words, words, "the apps show loom's words for who answered");
}

/// An agent card (`agent.list` items, Today's rows) is its item with its short name and when it finished.
#[test]
fn an_agent_card_says_when_it_finished() {
    use loom::domain::model::{Work, WorkState};
    use loom::domain::ops::today_board::{Row, finished_at};
    let expected: Value = serde_json::from_str(include_str!("../fixtures/contract/agent-card.json")).unwrap();
    let mut work: Work = serde_json::from_str(include_str!("../fixtures/cli/work.json")).unwrap();
    work.state = WorkState::Done;
    work.state_since = Some("2026-12-10T09:00:00Z".parse().unwrap());
    let card = Row {
        finished_at: finished_at(&work),
        work,
        pr: None,
        on: None,
        short: "Expiry email".into(),
        place: None,
        ask: None,
        health: None,
        stale: false,
        snoozed_until: Some("2027-01-05".into()),
    };
    assert_eq!(serde_json::to_value(&card).unwrap(), expected);
}

/// A session in the sidebar's list (`agent.list` and Today's `sessions`): one that stopped while its ask is open
/// stays, with when it ended.
#[test]
fn a_stopped_asker_stays_listed_with_when_it_ended() {
    use loom::domain::model::Stage;
    use loom::domain::ops::doing::{Ask, Live, SessionWork, State};
    let expected: Value = serde_json::from_str(include_str!("../fixtures/contract/live-session.json")).unwrap();
    let session = Live {
        id: "01JS0SESSION0000000000000".into(),
        name: "Kaminari".into(),
        state: State::Waits,
        minutes: 120,
        line: "Pick the plan page's look".into(),
        ask: Some(Ask { ask_id: "D-1".into(), kind: "decision", ask_name: "Pick the plan page's look".into() }),
        work: Some(SessionWork {
            id: "ITEM-868".into(),
            title: "loom vcs: a better git for agents".into(),
            short: "loom vcs".into(),
            stage: Stage::Building,
        }),
        ended_at: Some("2026-12-18T22:00:00Z".parse().unwrap()),
        resting: true,
    };
    assert_eq!(serde_json::to_value(&session).unwrap(), expected);
}

/// Every page operation has an args fixture, and each fixture round-trips through its args type.
#[test]
fn page_operation_args_round_trip() {
    use loom::domain::ops::mistake::Filter;
    use serde_json::Map;

    fn args<T: DeserializeOwned + Serialize>(name: &str, value: &Value) {
        let parsed = serde_json::from_value::<T>(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(&serde_json::to_value(parsed).unwrap(), value, "{name} round-trips");
    }
    fn empty(name: &str, value: &Value) {
        assert_eq!(value, &Value::Object(Map::new()), "{name} takes an empty object");
    }

    let all: Map<String, Value> = serde_json::from_str(include_str!("../fixtures/contract/page-args.json")).unwrap();
    let first = Operation::ALL.iter().position(|op| *op == Operation::NowGet).unwrap();
    let pages = &Operation::ALL[first..];
    assert_eq!(all.len(), pages.len(), "one fixture per page operation");
    for op in pages {
        let name = op.name();
        let value = all.get(name).unwrap_or_else(|| panic!("{name} has no args fixture"));
        use Operation::*;
        match op {
            NowGet | HomeGet | CardsList | BoardGet | RoomWho | RoomNow | RoomChannels | RoomOwner | RoomSnapshot
            | SecretWaiting | AgentsList
            | CoordGet | CapacityGet | EpicsList | PlannedGet | OverviewGet | ReleasesGet | ReviewList
            | NeedsYouGet
            | RulesList | LearningGet | DocsRecent | DigestGet | SettingsGet | SettingsList | SessionsList
            | SearchRecent | ThrottleOff => {
                empty(name, value)
            }
            SessionsRestore => args::<SessionsRestoreArgs>(name, value),
            DecisionGet | DecisionCard | DecisionDone | DecisionDrop | RoomMessage | RoomThread | SecretOpen | RunGet
            | SessionGet | SessionResume | WorkGet | WorkWhy | WorkPlanLive | WorkPlanReport | WorkBurnUp
            | RuleConfirm => {
                args::<ItemArgs>(name, value)
            }
            DecisionList => args::<DecisionListArgs>(name, value),
            SessionDescribe => args::<SessionDescribeArgs>(name, value),
            DecisionExplain => args::<ExplainArgs>(name, value),
            DecisionSupersede => args::<SupersedeArgs>(name, value),
            PlanApprove => args::<PlanApproveArgs>(name, value),
            PresenceSet => args::<AwayArgs>(name, value),
            NeedsYouMerge => args::<NeedsYouMergeArgs>(name, value),
            NeedsYouHold => args::<NeedsYouHoldArgs>(name, value),
            RoomStream => args::<StreamArgs>(name, value),
            RoomRead => args::<ReadArgs>(name, value),
            RoomPost => args::<PostArgs>(name, value),
            RoomThreads | RoomDigest => args::<HoursArgs>(name, value),
            RoomSearch => args::<RoomSearchArgs>(name, value),
            RoomEvents => args::<RoomEventsArgs>(name, value),
            RoomDeskPin => args::<DeskPinArgs>(name, value),
            RoomDeskUnpin => args::<DeskArgs>(name, value),
            RoomDeskHold => args::<DeskHoldArgs>(name, value),
            SecretSend => args::<SecretSendArgs>(name, value),
            SessionMessage => args::<MessageArgs>(name, value),
            SessionName => args::<NameArgs>(name, value),
            ClaimRelease => args::<ClaimArgs>(name, value),
            AreaRelease => args::<AreaArgs>(name, value),
            WorkComment => args::<CommentArgs>(name, value),
            WorkHandoffSet => args::<HandoffArgs>(name, value),
            WorkPlan => args::<PlanArgs>(name, value),
            WorkPrLink | WorkPrDismiss => args::<PrLinkArgs>(name, value),
            RoadmapGet => args::<RoadmapArgs>(name, value),
            RoadmapSeen => args::<SeenArgs>(name, value),
            RoadmapPromote => args::<PromoteArgs>(name, value),
            PlannedIssue => args::<IssueArgs>(name, value),
            PlannedPark => args::<ParkArgs>(name, value),
            ProgressGet | FlowGet => args::<WeeksArgs>(name, value),
            TeamGet => args::<DaysArgs>(name, value),
            InsightsGet | KpiGet => args::<WindowArgs>(name, value),
            InsightsTeam => args::<TeamInsightsArgs>(name, value),
            TrainGet => args::<TrainArgs>(name, value),
            ReviewSet => args::<ReviewSetArgs>(name, value),
            RuleRetire => args::<RetireArgs>(name, value),
            MistakesList => args::<Filter>(name, value),
            MistakeNote => args::<MistakeNoteArgs>(name, value),
            DocView => args::<DocArgs>(name, value),
            SearchQuery => args::<SearchArgs>(name, value),
            SearchPreview => args::<SearchPreviewArgs>(name, value),
            SearchChat => args::<SearchChatArgs>(name, value),
            SearchLog => args::<SearchLogArgs>(name, value),
            FeedGet => args::<FeedArgs>(name, value),
            CapacitySet => args::<CapacityArgs>(name, value),
            ThrottleOn => args::<ThrottleOnArgs>(name, value),
            SessionRest | SessionWake | SessionStop | RunStop | RunResume | WorkStart | WorkUnblock | WorkDoneCheck => {
                args::<ItemArgs>(name, value)
            }
            WorkNew => args::<NewWorkArgs>(name, value),
            WorkCancel | WorkBlock => args::<ItemsWhyArgs>(name, value),
            WorkSnooze => args::<SnoozeArgs>(name, value),
            WorkHorizon => args::<HorizonArgs>(name, value),
            WorkDone => args::<DoneArgs>(name, value),
            EvidenceQa => args::<QaArgs>(name, value),
            SharedArchiveMany => args::<SharedArchiveManyArgs>(name, value),
            other => panic!("{} is not a page operation", other.name()),
        }
    }
    let secret: SecretSendArgs = serde_json::from_value(all["secret.send"].clone()).unwrap();
    assert!(!format!("{secret:?}").contains(&secret.value), "a secret's value never reaches Debug");
}

/// Every town operation has an args fixture, and each round-trips through its args type.
#[test]
fn town_operation_args_round_trip() {
    use loom::contract::*;
    use serde_json::Map;

    fn args<T: DeserializeOwned + Serialize>(name: &str, value: &Value) {
        let parsed = serde_json::from_value::<T>(value.clone()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(&serde_json::to_value(parsed).unwrap(), value, "{name} round-trips");
    }
    let all: Map<String, Value> = serde_json::from_str(include_str!("../fixtures/contract/town-args.json")).unwrap();
    let town: Vec<Operation> = Operation::ALL.iter().copied().filter(|op| op.name().starts_with("town.")).collect();
    assert_eq!(all.len(), town.len(), "one fixture per town operation");
    for op in town {
        let name = op.name();
        let value = all.get(name).unwrap_or_else(|| panic!("{name} has no args fixture"));
        use Operation::*;
        match op {
            TownSnapshot | TownLaws | TownYard => assert_eq!(value, &Value::Object(Map::new()), "{name}"),
            TownNext => args::<TownNextArgs>(name, value),
            TownPin => args::<TownPinArgs>(name, value),
            TownUnpin | TownPlaque => args::<TownResidentArgs>(name, value),
            TownHold => args::<DeskHoldArgs>(name, value),
            TownRoute => args::<TownRouteArgs>(name, value),
            TownSay => args::<TownSayArgs>(name, value),
            TownReceipts => args::<TownLetterArgs>(name, value),
            TownLawMake => args::<TownLawMakeArgs>(name, value),
            TownLawRevoke => args::<TownLawArgs>(name, value),
            other => panic!("{} has no args type here", other.name()),
        }
    }
}

/// Reads only the web board used; the Mac app never called them.
const NEVER_CALLED: &str = "never called by the Mac app";

/// Ops the town view calls; it lands with the town app.
const TOWN_APP: &str = "the town view calls it; it lands with the town app";

/// Search ops the palette calls; it lands with the palette.
const PALETTE: &str = "the palette calls it; it lands with the palette";

/// Operations the Mac app no longer calls, each with what does its job now. Anything else loom offers the app must
/// be called from it, so no owner act goes missing in a redesign.
const REPLACED: &[(&str, &str)] = &[
    ("now.get", "Today reads today.get"),
    ("home.get", "Today reads today.get"),
    ("overview.get", "Today and Insights read today.get and insights.get"),
    ("board.get", "Work reads today.get cards and work.since"),
    ("cards.list", NEVER_CALLED),
    ("agent.list", "Work and the sessions list read today.get and sessions.list"),
    ("feed.get", "Today shows the digest from digest.get"),
    ("flow.get", "Insights reads its flow charts from insights.get"),
    ("epics.list", NEVER_CALLED),
    ("decision.get", "an ask reads its full card from today.get"),
    ("decision.card", NEVER_CALLED),
    ("work.get", "the item panel reads agent.get"),
    ("work.burnup", NEVER_CALLED),
    ("work.plan", "lanes move with agent.order, which plans and ranks in one write"),
    ("room.now", NEVER_CALLED),
    ("room.threads", NEVER_CALLED),
    ("room.search", NEVER_CALLED),
    ("room.owner", NEVER_CALLED),
    ("shared.jira", NEVER_CALLED),
    ("search.query", PALETTE),
    ("search.preview", PALETTE),
    ("search.chat", PALETTE),
    ("search.recent", PALETTE),
    ("search.log", PALETTE),
    ("room.snapshot", TOWN_APP),
    ("room.events", TOWN_APP),
    ("room.desk.pin", TOWN_APP),
    ("room.desk.unpin", TOWN_APP),
    ("room.desk.hold", TOWN_APP),
    ("town.snapshot", TOWN_APP),
    ("town.next", TOWN_APP),
    ("town.pin", TOWN_APP),
    ("town.unpin", TOWN_APP),
    ("town.hold", TOWN_APP),
    ("town.route", TOWN_APP),
    ("town.say", TOWN_APP),
    ("town.receipts", TOWN_APP),
    ("town.plaque", TOWN_APP),
    ("town.law.make", TOWN_APP),
    ("town.yard", TOWN_APP),
];

/// The Mac app's typed operation names, generated from `Operation::ALL`.
const SWIFT_OPS: &str = "../desktop/macos/Sources/Loom/LoomOp.swift";
const SWIFT_OPS_FILE: &str = "LoomOp.swift";

/// `github.connect.start` as a Swift case name: `githubConnectStart`.
fn swift_case(op: &str) -> String {
    let mut out = String::new();
    // Dots and underscores both start a new word: `needs_you.get` is `needsYouGet`.
    for (i, part) in op.split(['.', '_']).enumerate() {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            out.extend(if i == 0 { first.to_lowercase().collect::<Vec<_>>() } else { first.to_uppercase().collect() });
            out.extend(chars);
        }
    }
    out
}

fn swift_ops() -> String {
    let mut out = String::from(
        "// Generated from loom's operation list (loom/src/contract/desktop.rs); do not edit.\n\
         // LOOM_WRITE_SWIFT=1 cargo test --test desktop_contract writes it again.\n\n\
         /// An operation loom's core offers the app, by its wire name.\n\
         nonisolated enum LoomOp: String, Hashable, Sendable {\n",
    );
    for op in Operation::ALL {
        out.push_str(&format!("    case {} = \"{}\"\n", swift_case(op.name()), op.name()));
    }
    out.push_str("}\n");
    out
}

/// The Swift app calls loom only through `LoomOp`, so a misspelled or retired operation fails to compile.
#[test]
fn the_mac_apps_operation_names_are_generated_from_loom() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(SWIFT_OPS);
    let want = swift_ops();
    if std::env::var_os("LOOM_WRITE_SWIFT").is_some() {
        std::fs::write(&path, &want).unwrap();
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(have == want, "{SWIFT_OPS} is stale: run LOOM_WRITE_SWIFT=1 cargo test --test desktop_contract");
}

/// Swift source with its comments and string literals blanked, so only code is left to scan.
fn swift_code(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let at = |i: usize, s: &str| s.chars().enumerate().all(|(k, c)| chars.get(i + k) == Some(&c));
    while i < chars.len() {
        if at(i, "//") {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if at(i, "/*") {
            let mut depth = 0;
            while i < chars.len() {
                if at(i, "/*") {
                    depth += 1;
                    i += 2;
                } else if at(i, "*/") {
                    depth -= 1;
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            out.push(' ');
        } else if chars[i] == '#' || chars[i] == '"' {
            let hashes = chars[i..].iter().take_while(|c| **c == '#').count();
            if chars.get(i + hashes) != Some(&'"') {
                out.push(chars[i]);
                i += 1;
                continue;
            }
            let quotes = if at(i + hashes, "\"\"\"") { 3 } else { 1 };
            let close: String = "\"".repeat(quotes) + &"#".repeat(hashes);
            i += hashes + quotes;
            while i < chars.len() && !at(i, &close) {
                i += if chars[i] == '\\' && hashes == 0 { 2 } else { 1 };
            }
            i += close.chars().count();
            out.push_str("\"\"");
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// The identifiers used after a dot (`.claimRelease`, `LoomOp.claimRelease`), and every other identifier.
fn swift_names(code: &str) -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut dotted, mut bare) = (BTreeSet::new(), BTreeSet::new());
    let (mut word, mut before, mut last) = (String::new(), ' ', ' ');
    for c in code.chars().chain([' ']) {
        if c.is_alphanumeric() || c == '_' {
            if word.is_empty() {
                before = last;
            }
            word.push(c);
        } else if !word.is_empty() {
            let names = if before == '.' { &mut dotted } else { &mut bare };
            names.insert(std::mem::take(&mut word));
        }
        last = c;
    }
    (dotted, bare)
}

/// What the Mac app's Swift code names: identifiers after a dot, and the rest.
fn named_in_swift(dir: &std::path::Path, names: &mut (BTreeSet<String>, BTreeSet<String>)) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            named_in_swift(&path, names);
        } else if path.extension().is_some_and(|e| e == "swift") && !path.ends_with(SWIFT_OPS_FILE) {
            let (dotted, bare) = swift_names(&swift_code(&std::fs::read_to_string(&path).unwrap()));
            names.0.extend(dotted);
            names.1.extend(bare);
        }
    }
}

/// A name in a comment or a string is no call; one in code is.
#[test]
fn only_code_counts_as_calling_an_operation() {
    let commented = "/* .claimRelease */ // .claimRelease\nlet a = \".claimRelease \\\" .x\"\n\
                     let b = \"\"\"\n.claimRelease\n\"\"\"\nlet c = #\".claimRelease\"#\n.help(\"Same as claim.release\")";
    let (dotted, _) = swift_names(&swift_code(commented));
    assert!(!dotted.contains("claimRelease"), "{dotted:?}");
    assert!(dotted.contains("help"));
    let called = "await model.perform(OwnerAct(operation: .claimRelease, args: [:], done: \"x\"))";
    assert!(swift_names(&swift_code(called)).0.contains("claimRelease"));
}

#[test]
fn the_mac_app_calls_every_operation_loom_offers_it() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut names = (BTreeSet::new(), BTreeSet::new());
    named_in_swift(&root.join("../desktop/macos/Sources/Loom"), &mut names);
    let (called, other) = names;
    let ops: Vec<&str> = Operation::ALL.iter().map(|op| op.name()).collect();
    for op in &ops {
        let case = swift_case(op);
        assert!(!other.contains(&case), "{case} names something besides LoomOp.{case}: rename it");
    }
    for (op, _) in REPLACED {
        assert!(ops.contains(op), "{op} is listed as replaced but loom has no such operation");
        assert!(!called.contains(&swift_case(op)), "{op} is called by the app again: take it off the replaced list");
    }
    let missing: Vec<&str> = ops
        .iter()
        .copied()
        .filter(|op| !called.contains(&swift_case(op)) && !REPLACED.iter().any(|(r, _)| r == op))
        .collect();
    assert!(missing.is_empty(), "the Mac app no longer calls {missing:?}: restore each, or list what replaces it");
}
