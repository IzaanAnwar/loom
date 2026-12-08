use serde::{Deserialize, Serialize};

use crate::domain::model::Event;

macro_rules! operations {
    ($($variant:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Operation {
            $(#[serde(rename = $name)] $variant,)+
        }

        impl Operation {
            pub const ALL: &[Self] = &[$(Self::$variant,)+];

            pub fn name(self) -> &'static str {
                match self { $(Self::$variant => $name,)+ }
            }

            pub fn parse(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|operation| operation.name() == name)
            }
        }
    };
}

operations! {
    Today => "today.get",
    AgentList => "agent.list",
    TeamList => "team.list",
    AgentGet => "agent.get",
    SharedList => "shared.list",
    SharedCreate => "shared.create",
    SharedOrder => "shared.order",
    SharedJira => "shared.jira",
    DecisionAnswer => "decision.answer",
    SettingsSet => "settings.set",
    ChangesPoll => "changes.poll",
}

/// The agent board: work still going, or with `done` the newest finished items.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentListArgs {
    #[serde(default)]
    pub done: bool,
}

/// A person on the hub, as the new shared item dialog offers them for assignee.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Teammate {
    pub id: String,
    pub name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemArgs {
    pub id: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DecisionAnswerArgs {
    pub id: String,
    pub answer: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingArgs {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangesArgs {
    pub after_seq: i64,
    pub limit: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ChangesPage {
    pub events: Vec<Event>,
    pub next_seq: i64,
    pub changed: bool,
    pub has_more: bool,
}
