use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::domain::team::{Envelope, rules::PresenceRow};

use super::SharedItem;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Frame {
    Subscribe { after_seq: i64 },
    Change { seq: i64, item: SharedItem },
    /// Every shared item at `seq`, sent instead of changes the hub no longer keeps: it replaces the client's board.
    Snapshot { seq: i64, items: Vec<SharedItem> },
    /// A person's live sessions now. Presence is a snapshot outside the sequence, sent on subscribe and on change.
    Presence { person: String, at: Ts, sessions: Vec<PresenceRow> },
    Chat { seq: i64, envelope: Envelope },
    Receipt { seq: i64, message_id: String, person: String, status: ReceiptKind, at: Ts },
    /// A secret or file waits for this laptop: only its send id, as a wake. Its sealed payload comes only through
    /// the hub's one-time take.
    Sealed { seq: i64, message_id: String },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptKind {
    Delivered,
    Read,
}

impl Frame {
    /// The feed position a frame moves the cursor to; presence and subscribe are outside the sequence.
    pub fn seq(&self) -> Option<i64> {
        match self {
            Frame::Subscribe { .. } | Frame::Presence { .. } => None,
            Frame::Change { seq, .. } | Frame::Snapshot { seq, .. } | Frame::Chat { seq, .. }
            | Frame::Receipt { seq, .. } | Frame::Sealed { seq, .. } => Some(*seq),
        }
    }
}
