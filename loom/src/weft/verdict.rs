//! Verdicts and stamps (`week1-contracts.md` §2.2): every judged submission is stored as `{submission, stamp}`, and
//! its verdict is final.

use serde::Serialize;
use serde_json::{Value, json};

/// Why the hub rejected a submission (spec Appendix B). Every rejection is terminal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Reject {
    DuplicateIdConflict,
    MissingHead,
    PrerequisiteLost,
    /// The ask the op targets was joined into `live`.
    PrerequisiteJoined {
        live: String,
    },
    NotInFoldVersion,
    NotAuthorised,
    UvRequired,
    UvFromSession,
    ProvenanceUsed,
    IllegalTransition,
    Invariant(String),
    StaleFact,
}

impl Reject {
    /// The wire code (`invariant:<name>` for an invariant).
    pub fn code(&self) -> String {
        match self {
            Reject::DuplicateIdConflict => "duplicate_id_conflict".into(),
            Reject::MissingHead => "missing_head".into(),
            Reject::PrerequisiteLost => "prerequisite_lost".into(),
            Reject::PrerequisiteJoined { .. } => "prerequisite_joined".into(),
            Reject::NotInFoldVersion => "not_in_fold_version".into(),
            Reject::NotAuthorised => "not_authorised".into(),
            Reject::UvRequired => "uv_required".into(),
            Reject::UvFromSession => "uv_from_session".into(),
            Reject::ProvenanceUsed => "provenance_used".into(),
            Reject::IllegalTransition => "illegal_transition".into(),
            Reject::Invariant(name) => format!("invariant:{name}"),
            Reject::StaleFact => "stale_fact".into(),
        }
    }

    pub fn invariant(name: &str) -> Reject {
        Reject::Invariant(name.to_string())
    }
}

/// The hub's verdict on one submission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum Verdict {
    Accepted,
    /// A listed head moved, or a committed transition after `seen_seq` is incompatible: `winner` is the `rid` it lost
    /// to.
    Conflict {
        winner: String,
    },
    Rejected(Reject),
}

impl Verdict {
    pub fn is_accepted(&self) -> bool {
        matches!(self, Verdict::Accepted)
    }

    /// The verdict as stored and served: `"accepted"`, `{"conflict": rid}` or `{"rejected": code}` (with `live` for
    /// `prerequisite_joined`).
    pub fn to_json(&self) -> Value {
        match self {
            Verdict::Accepted => json!("accepted"),
            Verdict::Conflict { winner } => json!({"conflict": winner}),
            Verdict::Rejected(Reject::PrerequisiteJoined { live }) => {
                json!({"rejected": "prerequisite_joined", "live": live})
            }
            Verdict::Rejected(r) => json!({"rejected": r.code()}),
        }
    }
}

/// What the hub writes beside a submission. No hash covers it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    pub rid: String,
    pub hub_seq: u64,
    /// Milliseconds since the Unix epoch, strictly increasing.
    pub hub_at: i64,
    pub writer_epoch: u64,
    pub verdict: Verdict,
}

impl Stamp {
    pub fn to_json(&self) -> Value {
        json!({"rid": self.rid, "hub_seq": self.hub_seq, "hub_at": super::hlc::format_ts(self.hub_at),
               "writer_epoch": self.writer_epoch, "verdict": self.verdict.to_json()})
    }
}

/// A stored record: the submission as received and its stamp.
#[derive(Debug, Clone)]
pub struct Stored {
    pub submission: Value,
    pub stamp: Stamp,
}

/// A submission the hub refused before judging it (spec §5.4 check 1): it is counted, never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// Signature or cid invalid.
    BadSig,
    /// Not a weft/1 submission: not an object, a required field missing or mistyped, or a stamp key in it.
    Malformed(String),
    /// The hub is closed (its commit ledger is unavailable, or it is in recovery): nothing is judged, acked or run
    /// (spec Appendix B `hub_closed`).
    HubClosed,
}
