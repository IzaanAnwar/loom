use loom::contract::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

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
    fixture!("agent-list", AgentListArgs);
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
            | CoordGet | TeamGet | CapacityGet | EpicsList | PlannedGet | OverviewGet | ReleasesGet | ReviewList
            | RulesList | LearningGet | DocsRecent | DigestGet | SettingsGet | SettingsList | SessionsList => {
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
            InsightsGet | KpiGet => args::<WindowArgs>(name, value),
            InsightsTeam => args::<TeamInsightsArgs>(name, value),
            TrainGet => args::<TrainArgs>(name, value),
            ReviewSet => args::<ReviewSetArgs>(name, value),
            RuleRetire => args::<RetireArgs>(name, value),
            MistakesList => args::<Filter>(name, value),
            MistakeNote => args::<MistakeNoteArgs>(name, value),
            DocView => args::<DocArgs>(name, value),
            SearchQuery => args::<SearchArgs>(name, value),
            FeedGet => args::<FeedArgs>(name, value),
            CapacitySet => args::<CapacityArgs>(name, value),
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

