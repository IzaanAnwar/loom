//! The team room: room messages between people's laptops, each laptop's loom staying the source of truth.
//!
//! A teammate's message never makes an agent act blindly. Each laptop decides what gets in (inbound rules, per
//! sender and kind: deliver as data, hold for the owner, or drop with a notice) and what may leave (outbound rules:
//! shared team items, presence, usage and team messages; never decisions, approvals, desk chats, commands, file
//! contents, transcripts or secrets). Envelopes move through a `TeamTransport`: the hub over the network, or the
//! in-memory one in tests. Secrets and files never ride in an envelope: they go end-to-end encrypted to a person
//! (`sealed`), and the hub keeps only ciphertext.

pub mod envelope;
pub mod rules;
pub mod sealed;
pub mod shared;
pub mod transport;

pub use envelope::{ACCEPTS_ITEM_LABELS, Address, Envelope, TeamKind};
pub use transport::{MemoryHub, MemoryTransport, Pulled, TeamTransport};
