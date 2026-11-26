//! The hub keeps Jira in sync once for the whole team (CER-561), instead of every laptop: one card per team
//! outcome, its status moved from the rolled-up stage. It goes through the Atlassian CLI (`acli`) as the laptop's
//! sync does; the hub's host signs it in once.

use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use super::board;
use crate::domain::model::Stage;
use crate::error::{Error, Result};
use crate::jira::acli;
use crate::store::hub::HubStore;

const DEADLINE: Duration = Duration::from_secs(60);
pub const LABEL: &str = "loom-team";

#[derive(Clone, Debug, Default, Serialize)]
pub struct Synced {
    pub created: Vec<String>,
    pub moved: Vec<String>,
    pub failed: Vec<String>,
}

/// The Jira status a rolled-up stage maps to.
pub fn status_for(stage: Stage) -> &'static str {
    match stage {
        Stage::Planned => "To Do",
        Stage::InProd => "Done",
        Stage::Cancelled => "Done",
        _ => "In Progress",
    }
}

/// One pass: a card for each outcome without one, and each card's status moved to its outcome's stage.
pub fn sync(db: &dyn HubStore, project: &str, issue_type: &str, now: crate::clock::Ts) -> Result<Synced> {
    if project.is_empty() || !project.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()) {
        return Err(Error::usage("--project is a Jira project key, such as ENG"));
    }
    let mut out = Synced::default();
    let b = board::board(db, now)?;
    for v in b.outcomes {
        let mut o = v.outcome.clone();
        if o.jira_key.is_none() {
            let text = format!("{} on the team board (written by loom). Status follows its items' facts.", o.id);
            let c = acli::Create {
                project: project.to_string(),
                issue_type: issue_type.to_string(),
                summary: format!("{} {}", o.id, o.title),
                description: json!({"type": "doc", "version": 1, "content": [
                    {"type": "paragraph", "content": [{"type": "text", "text": text}]}]}),
                labels: vec![LABEL.to_string()],
                assignee: None,
                parent: None,
                due: None,
            };
            match acli::create(&c, DEADLINE) {
                Ok(key) => {
                    o.jira_key = Some(key);
                    o.jira_status = Some(status_for(Stage::Planned).to_string());
                    db.update_outcome(&o)?;
                    out.created.push(o.id.clone());
                }
                Err(e) => {
                    out.failed.push(format!("{}: {e}", o.id));
                    continue;
                }
            }
        }
        let want = status_for(v.stage);
        if let Some(key) = o.jira_key.clone()
            && o.jira_status.as_deref() != Some(want)
        {
            match acli::transition(&key, want, DEADLINE) {
                Ok(()) => {
                    o.jira_status = Some(want.to_string());
                    db.update_outcome(&o)?;
                    out.moved.push(format!("{} {want}", o.id));
                }
                Err(e) => out.failed.push(format!("{}: {e}", o.id)),
            }
        }
    }
    Ok(out)
}
