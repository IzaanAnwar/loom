use serde::{Deserialize, Serialize};

use crate::clock::Ts;
use crate::domain::team::{Envelope, rules::PresenceRow, sealed::Boxed};

use super::SharedItem;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Frame {
    Subscribe { after_seq: i64 },
    Change { seq: i64, item: SharedItem },
    Presence { seq: i64, person: String, at: Ts, sessions: Vec<PresenceRow> },
    Chat { seq: i64, envelope: Envelope },
    Receipt { seq: i64, message_id: String, person: String, status: ReceiptKind, at: Ts },
    Sealed { seq: i64, message_id: String, sender_laptop: String, payload: Boxed },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptKind {
    Delivered,
    Read,
}
