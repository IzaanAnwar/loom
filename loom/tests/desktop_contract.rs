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
    fixture!("repo-pick", RepoPickArgs);
    fixture!("github-status", GithubStatus);
    fixture!("github-repo", GithubRepo);
}
