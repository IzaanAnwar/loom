//! What laptops share through the hub besides envelopes (CER-632), so agents on different laptops work as one room:
//! which session holds which item, branch, PR or repo area (claims), who owns an item when no session does, how far
//! each team message got (receipts), and whether a teammate's item that one of ours waits on has merged or shipped.
//! One exchange per link pass (`TeamSync` out, `TeamState` back); every part is optional, so a switch that is off
//! sends nothing for it.

use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::error::{Error, Result};

/// One claim a session holds, as teammates see it: what (`work`, `branch`, `pr` or `area`), its key (an item id, a
/// branch, a PR URL, an area glob or `*`), the repo when known, and the session by its room name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamClaim {
    /// Set by the hub from the laptop's token.
    #[serde(default)]
    pub person: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub kind: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    pub at: Ts,
}

pub const CLAIM_KINDS: [&str; 4] = ["work", "branch", "pr", "area"];
/// The most claims one laptop shares.
pub const MAX_CLAIMS: usize = 500;

/// An item id: `PREFIX-n`.
pub fn is_work_id(s: &str) -> bool {
    s.split_once('-').is_some_and(|(p, n)| {
        !p.is_empty()
            && p.len() <= 20
            && p.chars().all(|c| c.is_ascii_alphanumeric())
            && n.parse::<u64>().is_ok_and(|n| n > 0)
    })
}

/// A git branch name: ref characters only, no `..`, not starting with `-`.
pub fn is_branch(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.starts_with(['-', '/'])
        && !s.contains("..")
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./+".contains(c))
}

/// A repo's short name.
pub fn is_repo(s: &str) -> bool {
    !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

/// An area glob (`*` for the whole repo).
fn is_glob(s: &str) -> bool {
    !s.is_empty() && s.len() <= 200 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./*?[]{},".contains(c))
}

/// A session's room name, or none: what a teammate's laptop may say about a session.
pub fn check_session(s: Option<&str>) -> Result<()> {
    match s {
        Some(s) if crate::domain::ops::claim::check_session_name(s).is_err() || s.chars().any(char::is_control) => {
            Err(Error::usage("a team claim's session is a room name"))
        }
        _ => Ok(()),
    }
}

impl TeamClaim {
    /// A claim fit to leave or enter a laptop: a known kind with a key of its shape (an item id, a PR URL, a branch,
    /// an area glob), a room-name session, a short repo name, and nothing credential-like or with control characters.
    pub fn check(&self) -> Result<()> {
        let key_ok = match self.kind.as_str() {
            "work" => is_work_id(&self.key),
            "pr" => crate::gh::parse_pr_url(&self.key).is_ok() && !self.key.chars().any(|c| c.is_whitespace()),
            "branch" => is_branch(&self.key),
            "area" => is_glob(&self.key),
            _ => return Err(Error::usage(format!("a team claim is one of {}", CLAIM_KINDS.join(", ")))),
        };
        if !key_ok {
            return Err(Error::usage(format!("a team {} claim's key is not the shape of one", self.kind)));
        }
        check_session(self.session.as_deref())?;
        if self.repo.as_deref().is_some_and(|r| !is_repo(r)) {
            return Err(Error::usage("a team claim's repo is a repo's short name"));
        }
        let fields = [Some(&self.key), self.session.as_ref(), self.repo.as_ref()];
        if fields
            .into_iter()
            .flatten()
            .any(|f| f.chars().any(char::is_control) || crate::domain::mask::credential_in(f).is_some())
        {
            return Err(Error::usage("a team claim carries no control characters or credentials"));
        }
        Ok(())
    }

    /// `person/session`, or the person when no named session holds it.
    pub fn holder(&self) -> String {
        match &self.session {
            Some(s) => format!("{}/{s}", self.person),
            None => self.person.clone(),
        }
    }
}

/// Who owns an item, a PR or a repo area on the team board when no session claims it: a team outcome's assignee, a
/// teammate's item under an outcome (with its PRs), or a repo area reservation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkOwner {
    pub person: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<String>,
}

impl WorkOwner {
    /// An owner row fit to keep: a person's id, an item id, a short repo name and PR URLs.
    pub fn check(&self) -> bool {
        crate::domain::team::Address::parse(&self.person).is_some_and(|a| a.session.is_none())
            && self.work.as_deref().is_none_or(is_work_id)
            && self.repo.as_deref().is_none_or(is_repo)
            && self.prs.len() <= 20
            && self.prs.iter().all(|p| crate::gh::parse_pr_url(p).is_ok() && !p.chars().any(char::is_whitespace))
    }
}

/// How far a team message got on its recipient's laptop, furthest last; `dropped` ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    /// Kept for the recipient's owner by their inbound rules or switches.
    Held,
    /// In a session's inbox there.
    Delivered,
    /// That session read it.
    Read,
    /// Their laptop turned it away.
    Dropped,
}

impl ReceiptState {
    pub fn as_str(self) -> &'static str {
        match self {
            ReceiptState::Held => "held",
            ReceiptState::Delivered => "delivered",
            ReceiptState::Read => "read",
            ReceiptState::Dropped => "dropped",
        }
    }

    pub fn is_final(self) -> bool {
        matches!(self, ReceiptState::Read | ReceiptState::Dropped)
    }
}

/// One envelope's receipt: its id, how far it got, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub id: String,
    pub state: ReceiptState,
    pub at: Ts,
    /// The session it reached there, by its room name, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// A teammate's item one of ours waits on: a team outcome (`person` none) or `person`'s item under one.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DepRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub work: String,
}

impl DepRef {
    pub fn label(&self) -> String {
        match &self.person {
            Some(p) => format!("{p}:{}", self.work),
            None => self.work.clone(),
        }
    }
}

/// Where a watched item stands on the team board: when it first merged and when it reached prod.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DepState {
    pub dep: DepRef,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shipped_at: Option<Ts>,
}

/// What a laptop sends in one exchange.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeamSync {
    /// This laptop's live claims, all of them (they replace what it sent before); `None` leaves them as they are.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claims: Option<Vec<TeamClaim>>,
    /// Receipts for envelopes this laptop received.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub receipts: Vec<Receipt>,
    /// Envelopes this laptop sent whose receipts it wants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sent: Vec<String>,
    /// Teammates' items this laptop's items wait on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deps: Vec<DepRef>,
}

/// The most entries of each list one exchange carries.
pub const MAX_LIST: usize = 1_000;
/// The most waits on teammates' items one exchange asks about (each costs the hub two indexed queries).
pub const MAX_DEPS: usize = 100;

/// What the hub answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TeamState {
    /// Every other person's live claims.
    #[serde(default)]
    pub claims: Vec<TeamClaim>,
    #[serde(default)]
    pub owners: Vec<WorkOwner>,
    /// Receipts for the `sent` envelopes that have any.
    #[serde(default)]
    pub receipts: Vec<Receipt>,
    #[serde(default)]
    pub deps: Vec<DepState>,
}
