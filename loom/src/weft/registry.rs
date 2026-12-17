//! The op registry (spec Appendix A): every op type of weft/1, the principal kinds that may author it, whether it
//! needs a person's uv, and the fold version that introduced it. The hub judges every op against it (§5.4 checks 3
//! to 5); an op type that isn't here is outside every fold version.

/// The kind of principal an author address names (`person:`, `session:`, `agent:`, `service:`, `node:`, and the
/// active writer, `hub:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Person,
    Session,
    Agent,
    Service,
    Node,
    Writer,
}

impl Kind {
    /// The kind an address names, by its prefix.
    pub fn of(principal: &str) -> Option<Kind> {
        let (prefix, rest) = principal.split_once(':')?;
        if rest.is_empty() {
            return None;
        }
        Some(match prefix {
            "person" => Kind::Person,
            "session" => Kind::Session,
            "agent" => Kind::Agent,
            "service" => Kind::Service,
            "node" => Kind::Node,
            "hub" => Kind::Writer,
            _ => return None,
        })
    }
}

/// When an op needs a person's uv.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Uv {
    Never,
    Always,
    /// Decided by the object's fold on current state: an answer or supersede on a gate or permission ask (and, with
    /// A2, a channel below L2 or a confirmation that adds scope); a person's dissent settlement; a promise acceptance
    /// under the space's policy.
    Conditional,
}

/// What the registry says of one op type.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub op: &'static str,
    /// Principal kinds that may author it. The object-specific part (the addressee, the asker, the lease holder) is
    /// the fold's check, made on the hub's current state.
    pub authors: &'static [Kind],
    pub uv: Uv,
    /// A timer or executor op: only the active writer authors it (A0-F13).
    pub writer_only: bool,
    /// The fold version that introduced it.
    pub since: u32,
}

/// The fold versions this implementation knows.
pub const KNOWN_FOLD_VERSIONS: &[u32] = &[1];

use Kind::*;

const ANY: &[Kind] = &[Person, Session, Agent, Service, Node];
const ACTORS: &[Kind] = &[Person, Session, Agent, Service];
const PEOPLE: &[Kind] = &[Person];
const NODE: &[Kind] = &[Node];
const SERVICE: &[Kind] = &[Service];
const WRITER: &[Kind] = &[Writer];

const fn e(op: &'static str, authors: &'static [Kind], uv: Uv) -> Entry {
    Entry { op, authors, uv, writer_only: false, since: 1 }
}

const fn timer(op: &'static str) -> Entry {
    Entry { op, authors: WRITER, uv: Uv::Never, writer_only: true, since: 1 }
}

/// The weft/1 registry, spec Appendix A, every row. Object-specific authorship (addressee, asker, holder, grantor)
/// is checked by each fold.
pub const REGISTRY: &[Entry] = &[
    // Ask (§6.1).
    e("ask.open", ACTORS, Uv::Never),
    e("ask.reword", ACTORS, Uv::Never),
    e("ask.withdraw", ACTORS, Uv::Never),
    e("ask.close", ACTORS, Uv::Never),
    e("ask.vet", &[Session, Agent, Service, Node, Writer], Uv::Never),
    e("ask.join", ANY, Uv::Never),
    e("ask.explain", PEOPLE, Uv::Never),
    e("ask.hold", PEOPLE, Uv::Never),
    e("ask.correct", PEOPLE, Uv::Never),
    e("ask.relay", &[Session, Agent, Node], Uv::Never),
    e("ask.interpret", &[Session, Agent, Node], Uv::Never),
    e("ask.answer", PEOPLE, Uv::Conditional),
    e("ask.supersede", PEOPLE, Uv::Conditional),
    e("ask.confirm", PEOPLE, Uv::Conditional),
    timer("ask.default"),
    timer("ask.escalate"),
    e("ask.split_assign", NODE, Uv::Never),
    // Ruling (§6.2).
    e("ruling.propose", ANY, Uv::Never),
    e("ruling.flag_conflict", ANY, Uv::Never),
    e("ruling.state", PEOPLE, Uv::Always),
    e("ruling.confirm", PEOPLE, Uv::Always),
    e("ruling.amend", PEOPLE, Uv::Always),
    e("ruling.supersede", PEOPLE, Uv::Always),
    e("ruling.retire", PEOPLE, Uv::Always),
    e("ruling.decline", PEOPLE, Uv::Never),
    e("ruling.cite", NODE, Uv::Never),
    timer("review.due"),
    // Grant, receipts, approvals and attempts (§6.3, §9.3).
    e("grant.propose", ANY, Uv::Never),
    e("grant.activate", PEOPLE, Uv::Always),
    e("grant.resume", PEOPLE, Uv::Always),
    e("grant.renew", PEOPLE, Uv::Always),
    e("grant.amend", PEOPLE, Uv::Always),
    e("grant.revoke", PEOPLE, Uv::Always),
    e("grant.decline", PEOPLE, Uv::Never),
    e("grant.delegate", ACTORS, Uv::Never),
    e("grant.suspend", &[Person, Writer], Uv::Never),
    timer("grant.expire"),
    e("receipt.record", SERVICE, Uv::Never),
    e("approval.give", PEOPLE, Uv::Always),
    e("approval.void", PEOPLE, Uv::Always),
    timer("approval.expire"),
    timer("action.intent"),
    timer("action.started"),
    timer("action.lapsed"),
    e("action.result", SERVICE, Uv::Never),
    e("action.reconciled", SERVICE, Uv::Never),
    // Fact (§6.4).
    e("fact.assert", ANY, Uv::Never),
    e("fact.retract", ANY, Uv::Never),
    e("fact.derive", NODE, Uv::Never),
    e("fact.watch", ANY, Uv::Never),
    e("fact.unwatch", ANY, Uv::Never),
    e("probe.publish", ANY, Uv::Never),
    e("probe.evaluate", ANY, Uv::Never),
    // Wait (§6.5).
    e("wait.arm", &[Person, Session, Agent, Node], Uv::Never),
    e("wait.fire", &[Person, Session, Agent, Service, Node, Writer], Uv::Never),
    e("wait.supersede", &[Person, Session, Agent, Service, Node, Writer], Uv::Never),
    e("wait.done", &[Person, Session, Agent, Service, Node, Writer], Uv::Never),
    e("wait.cancel", &[Person, Session, Agent, Node], Uv::Never),
    e("wait.action_result", &[Service, Node, Writer], Uv::Never),
    e("wait.move", ANY, Uv::Never),
    timer("wait.lease"),
    timer("wait.timeout"),
    // Promise (§6.6).
    e("promise.draft", ACTORS, Uv::Never),
    e("promise.freeze", ACTORS, Uv::Never),
    e("promise.check", ACTORS, Uv::Never),
    e("promise.mutate", &[Session, Agent], Uv::Never),
    e("promise.predict", &[Session, Agent], Uv::Never),
    e("promise.accept", PEOPLE, Uv::Conditional),
    e("promise.reject", PEOPLE, Uv::Conditional),
    e("promise.retire", PEOPLE, Uv::Conditional),
    e("promise.result", SERVICE, Uv::Never),
    e("promise.surprise", SERVICE, Uv::Never),
    // Dissent (§6.7).
    e("dissent.raise", ANY, Uv::Never),
    e("dissent.concur", ANY, Uv::Never),
    e("dissent.disagree", ANY, Uv::Never),
    e("dissent.commit", ACTORS, Uv::Never),
    e("dissent.reveal", ACTORS, Uv::Never),
    e("dissent.check", ACTORS, Uv::Never),
    e("dissent.settle", &[Person, Service], Uv::Conditional),
    e("dissent.withdraw", ACTORS, Uv::Never),
    e("dissent.escalate", NODE, Uv::Never),
    // Plan (§6.8).
    e("bet.propose", ANY, Uv::Never),
    e("item.create", ANY, Uv::Never),
    e("slice.declare", ANY, Uv::Never),
    e("proof.declare", ANY, Uv::Never),
    e("dep.add", ANY, Uv::Never),
    e("bet.accept", PEOPLE, Uv::Never),
    e("bet.amend", PEOPLE, Uv::Never),
    e("bet.pause", PEOPLE, Uv::Never),
    e("bet.close", PEOPLE, Uv::Never),
    e("bet.kill", PEOPLE, Uv::Never),
    e("item.promote", PEOPLE, Uv::Never),
    e("slice.drop", PEOPLE, Uv::Never),
    e("proof.amend", PEOPLE, Uv::Never),
    e("item.amend", ACTORS, Uv::Never),
    e("item.cancel", ACTORS, Uv::Never),
    e("slice.add", ANY, Uv::Never),
    e("plan.scope_grew", ANY, Uv::Never),
    e("dep.confirm", ACTORS, Uv::Never),
    e("dep.remove", ACTORS, Uv::Never),
    e("claim.take", ACTORS, Uv::Never),
    e("claim.renew", ACTORS, Uv::Never),
    e("claim.release", ACTORS, Uv::Never),
    e("claim.move", PEOPLE, Uv::Never),
    timer("claim.lapse"),
    e("plan.forecast", NODE, Uv::Never),
    e("plan.trigger", NODE, Uv::Never),
    // Message, address and presence (§6.9 to §6.11).
    e("msg.send", ANY, Uv::Never),
    e("msg.reply", ANY, Uv::Never),
    e("msg.readback", ANY, Uv::Never),
    e("msg.withdraw", ANY, Uv::Never),
    e("msg.accept", ACTORS, Uv::Never),
    e("msg.receipt", NODE, Uv::Never),
    timer("msg.forward"),
    timer("msg.default"),
    timer("msg.expire"),
    e("msg.hear", ANY, Uv::Never),
    e("presence.set", ANY, Uv::Never),
    e("presence.ended", NODE, Uv::Never),
    e("role.assign", PEOPLE, Uv::Never),
    e("role.unassign", PEOPLE, Uv::Never),
    e("alias.set", PEOPLE, Uv::Never),
    e("mailbox.policy", PEOPLE, Uv::Never),
    // The writer (§5.6).
    timer("recovery.window_open"),
    timer("recovery.window_close"),
    e("recovery.reopen", PEOPLE, Uv::Always),
    e("writer.promote", PEOPLE, Uv::Always),
    // Identity, access and policy (§4, §5.7, §9.1).
    e("device.enroll", PEOPLE, Uv::Always),
    e("device.rotate", PEOPLE, Uv::Always),
    e("device.revoke", PEOPLE, Uv::Always),
    e("uv_key.pair", PEOPLE, Uv::Always),
    e("person.recover", PEOPLE, Uv::Always),
    e("service.enroll", PEOPLE, Uv::Always),
    e("service.rotate", PEOPLE, Uv::Always),
    e("service.revoke", PEOPLE, Uv::Always),
    e("scope.create", PEOPLE, Uv::Never),
    e("scope.add", PEOPLE, Uv::Never),
    e("scope.remove", PEOPLE, Uv::Never),
    e("policy.set", PEOPLE, Uv::Always),
];

/// The registry entry of `op`, if it is in a fold version at or below `pinned`.
pub fn entry(op: &str, pinned: u32) -> Option<&'static Entry> {
    REGISTRY.iter().find(|e| e.op == op && e.since <= pinned)
}

/// The fields a weft/1 submission may carry (spec §5.1); any other is outside the fold version.
pub const FIELDS: &[&str] = &[
    "weft",
    "op",
    "id",
    "obj",
    "space",
    "author",
    "at",
    "hlc",
    "author_seq",
    "prev_author",
    "deps",
    "seen_seq",
    "fold_version",
    "expect_head",
    "body",
    "refs",
    "taint",
    "provenance",
    "cid",
    "sig",
    "uv",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_timer_is_the_writers_alone() {
        for t in [
            "ask.default",
            "ask.escalate",
            "wait.timeout",
            "grant.expire",
            "approval.expire",
            "msg.default",
            "msg.expire",
            "claim.lapse",
            "wait.lease",
            "review.due",
            "action.lapsed",
        ] {
            let e = entry(t, 1).unwrap_or_else(|| panic!("{t}"));
            assert!(e.writer_only && e.authors == [Kind::Writer], "{t}");
        }
        let ops: std::collections::BTreeSet<&str> = REGISTRY.iter().map(|e| e.op).collect();
        assert_eq!(ops.len(), REGISTRY.len(), "each op once");
        assert!(entry("ask.reopen", 1).is_none(), "not an op of weft/1");
    }

    #[test]
    fn a_principal_kind_is_its_prefix() {
        assert_eq!(Kind::of("session:ana/Kaze#01JFB2C4"), Some(Kind::Session));
        assert_eq!(Kind::of("hub:writer"), Some(Kind::Writer));
        assert_eq!(Kind::of("person:"), None);
        assert_eq!(Kind::of("robot:x"), None);
    }
}
