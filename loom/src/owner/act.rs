//! Which owner acts are critical. Every owner proof names its act; a critical act asks every time with loom's
//! words, an ordinary one passes on the unlock window (`super::window`) or the board's sign-in.
//!
//! Critical, each asked every time:
//! - `Grant`: agents' full access, who may act on an answer (`decide scope`), a guest in the room, linking this laptop
//!   to a team hub.
//! - `FullThrottle`: turning full throttle on.
//! - `Prod`: a prod or release gate, a prod tag or release.
//! - `Secret`: the vault (put, grant, the owner's own `secret exec`), a teammate's sealed secret or file, trusting a
//!   teammate's laptop keys, sending a message that looked like it carried a credential.
//! - `Money`: a setting or config key about money, pricing or payments.
//! - `Delete`: deleting data or other people's work.
//! - `OwnerIdentity`: who the owner is (`[self]`) or how he is proven (`owner.*` settings).
//!
//! Ordinary: answering decisions and merge or done gates, the owner's look, settings and config keys not named above
//! (who merges included), rules, the roadmap, plans, capacity, sync writes, rekey, moves, links, session rests.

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
    Delete,
    OwnerIdentity,
    Ordinary,
}

/// Words in a setting or config key that make it about money.
const MONEY_WORDS: [&str; 9] =
    ["money", "price", "pricing", "stripe", "billing", "payment", "invoice", "refund", "payout"];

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
            Act::Delete => "delete",
            Act::OwnerIdentity => "owner_identity",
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

    /// A setting or a dotted config key: who the owner is or how he is proven, money, else ordinary.
    pub fn of_key(key: &str) -> Act {
        let key = key.to_ascii_lowercase();
        if key == "self" || key.starts_with("self.") || key.starts_with("owner.") {
            return Act::OwnerIdentity;
        }
        if MONEY_WORDS.iter().any(|w| key.contains(w)) {
            return Act::Money;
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
        assert_eq!(Act::of_key("merge.agent_repos"), Act::Ordinary);
        assert_eq!(Act::of_key("capacity.builders"), Act::Ordinary);
        assert_eq!(Act::of_keys(["capacity.builders", "self.name"]), Act::OwnerIdentity);
        assert!(!Act::Ordinary.critical() && Act::Grant.critical());
    }
}
