//! Which owner acts are critical. Every owner proof names its act; a critical act asks every time with loom's
//! words, an ordinary one passes on the unlock window (`super::window`) or the board's sign-in.
//!
//! Critical, each asked every time:
//! - `Grant`: agents' full access, who may act on an answer (`decide scope`), a guest in the room, linking this laptop
//!   to a team hub.
//! - `FullThrottle`: turning full throttle on.
//! - `Prod`: a prod or release gate, a prod tag or release.
//! - `Secret`: the vault (put, grant, the owner's own `secret exec`), a teammate's sealed secret or file, trusting a
//!   teammate's laptop keys, sending a message that looked like it carried a credential, what never leaves the
//!   laptop (`link.private`).
//! - `Money`: a setting or config key about money, pricing or payments.
//! - `Merge`: who merges, or the checks that guard a merge (`merge.*`, `[council]`, `[local_proof]`, `[deploy]`,
//!   the `[domain]` paths that select checks, `agent.ancestors`), and handing the owner's PR to an agent.
//! - `Delete`: deleting data or other people's work (`search forget`, `link leave`), and stopping a running agent,
//!   whose unsaved work goes with it.
//! - `OwnerIdentity`: who the owner is (`[self]`) or how he is proven (`owner.*` settings).
//! - `Script`: running a script an agent asked for, from Needs you.
//! - `OwnerSetting`: applying an agent's ask to change an owner-only setting (`principles.*`, `team.*`).
//! - `Batch`: one bulk button covering many rows.
//!
//! Ordinary: answering decisions and merge or done gates, the owner's look, other settings and config keys, rules,
//! the roadmap, plans, capacity, sync writes, rekey, moves, links, session rests.
//!
//! An agent's relayed config change passes on the window only when every key is on `WINDOW_KEYS`; any other asks.

use serde::Serialize;

use crate::domain::model::GateFor;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Act {
    Grant,
    FullThrottle,
    Prod,
    Secret,
    Money,
    Merge,
    Delete,
    OwnerIdentity,
    /// Running a script an agent asked the owner to run.
    Script,
    /// A setting only the owner changes that has no system check of its own (`principles.*`, `team.*`), applied
    /// for an agent's ask.
    OwnerSetting,
    /// Many rows at once from one bulk button.
    Batch,
    Ordinary,
}

/// Key prefixes for who merges and the checks that guard a merge.
const MERGE_KEYS: [&str; 6] = ["merge", "council", "local_proof", "deploy", "domain", "agent.ancestors"];

/// Config keys harmless enough for an agent's relayed change to pass on the owner's window: what the board shows.
const WINDOW_KEYS: [&str; 2] = ["today", "kpi"];

/// Whether `key` is under one of `prefixes` (the key itself or a dotted child).
fn under(key: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|k| key == *k || key.starts_with(&format!("{k}.")))
}

/// Whether an agent's relayed change of config `key` may pass on the owner's unlock window.
pub fn passes_on_window(key: &str) -> bool {
    under(&key.to_ascii_lowercase(), &WINDOW_KEYS)
}

/// Words in a setting or config key that make it about money.
const MONEY_WORDS: [&str; 9] =
    ["money", "price", "pricing", "stripe", "billing", "payment", "invoice", "refund", "payout"];

/// Whether `text` names money: prices, billing, payments, Stripe and the like.
pub fn names_money(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    MONEY_WORDS.iter().any(|w| text.contains(w))
}

impl Act {
    pub fn critical(self) -> bool {
        self != Act::Ordinary
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Act::Grant => "grant",
            Act::FullThrottle => "full_throttle",
            Act::Prod => "prod",
            Act::Secret => "secret",
            Act::Money => "money",
            Act::Merge => "merge",
            Act::Delete => "delete",
            Act::OwnerIdentity => "owner_identity",
            Act::Script => "script",
            Act::OwnerSetting => "owner_setting",
            Act::Batch => "batch",
            Act::Ordinary => "ordinary",
        }
    }

    /// A gate's answer: a release or prod gate is critical, a merge or done gate ordinary.
    pub fn of_gate(gate: Option<GateFor>) -> Act {
        match gate {
            Some(GateFor::Release | GateFor::Prod) => Act::Prod,
            _ => Act::Ordinary,
        }
    }

    /// Stopping a running session or helper: its unsaved work is lost, so it asks like a delete.
    pub fn of_stop() -> Act {
        Act::Delete
    }

    /// Approving a proposed plan, which creates its items: ordinary.
    pub fn of_plan() -> Act {
        Act::Ordinary
    }

    /// A setting or a dotted config key: who the owner is or how he is proven, money, who merges, else ordinary.
    pub fn of_key(key: &str) -> Act {
        let key = key.to_ascii_lowercase();
        if key == "self" || key.starts_with("self.") || key.starts_with("owner.") {
            return Act::OwnerIdentity;
        }
        if names_money(&key) {
            return Act::Money;
        }
        if under(&key, &MERGE_KEYS) {
            return Act::Merge;
        }
        if under(&key, &["link.private"]) {
            return Act::Secret;
        }
        Act::Ordinary
    }

    /// Several keys changed at once: critical when any of them is.
    pub fn of_keys<'a>(keys: impl IntoIterator<Item = &'a str>) -> Act {
        keys.into_iter().map(Act::of_key).find(|a| a.critical()).unwrap_or(Act::Ordinary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_listed_acts_are_critical() {
        assert_eq!(Act::of_gate(Some(GateFor::Prod)), Act::Prod);
        assert_eq!(Act::of_gate(Some(GateFor::Release)), Act::Prod);
        assert_eq!(Act::of_gate(Some(GateFor::Merge)), Act::Ordinary);
        assert_eq!(Act::of_gate(None), Act::Ordinary);
        assert_eq!(Act::of_key("self.gh_login"), Act::OwnerIdentity);
        assert_eq!(Act::of_key("owner.unlock_for"), Act::OwnerIdentity);
        assert_eq!(Act::of_key("billing.plan"), Act::Money);
        assert_eq!(Act::of_key("app.stripe_mode"), Act::Money);
        for key in
            ["merge.agent_repos", "merge.local_proof_repos", "council.check", "local_proof.commands", "deploy.repos"]
        {
            assert_eq!(Act::of_key(key), Act::Merge, "{key}");
        }
        assert_eq!(Act::of_key("agent.ancestors"), Act::Merge);
        assert_eq!(Act::of_key("domain.schema.paths"), Act::Merge, "the paths that select checks");
        assert_eq!(Act::of_key("link.private.paths"), Act::Secret);
        assert!(passes_on_window("today.utc_offset_minutes") && passes_on_window("kpi.e2e_checks"));
        let asks = ["domain.schema.paths", "review.high.model", "store.path", "qa.e2e.app.workflow", "gh.owner"];
        for key in asks.into_iter().chain(["link.private.paths", "capacity.builders", "sync.interval", "todayx"]) {
            assert!(!passes_on_window(key), "{key}");
        }
        assert_eq!(Act::of_key("agent.names"), Act::Ordinary);
        assert_eq!(Act::of_key("merger.x"), Act::Ordinary);
        assert_eq!(Act::of_key("capacity.builders"), Act::Ordinary);
        assert_eq!(Act::of_keys(["capacity.builders", "self.name"]), Act::OwnerIdentity);
        assert!(!Act::of_plan().critical());
        assert!(Act::of_stop().critical(), "stopping an agent loses its unsaved work");
        assert!(!Act::Ordinary.critical() && Act::Grant.critical());
    }
}
