//! The team room: room messages between people's laptops, each laptop's loom staying the source of truth.
//!
//! A teammate's message never makes an agent act blindly. Each laptop decides what gets in (inbound rules, per
//! sender and kind: deliver as data, hold for the owner, or drop with a notice) and what may leave (outbound rules:
//! shared team items, presence, usage and team messages; never decisions, approvals, desk chats, commands, file
//! contents, transcripts or secrets). Envelopes move through a `TeamTransport`: the hub over the network, or the
//! in-memory one in tests.

pub mod envelope;
pub mod rules;
pub mod transport;

pub use envelope::{Address, Envelope, TeamKind};
pub use transport::{MemoryHub, MemoryTransport, Pulled, TeamTransport};
