//! Weft 1 (CER-859): typed shared work state for people and agent sessions. The spec is
//! `briefs/reports/cer-859/spec.md`; the byte, verdict and cache contract is `week1-contracts.md` §2.
//!
//! A0, the hub fold and cache: record bytes and identity (`jcs`, `id`, `hlc`, `refs`), the op registry, verdicts and
//! stamps, the hub's judging fold over the object folds (`hub`, `fold/<type>.rs`), the device cache with its outbox
//! (`cache`, and `local` in loom's database), a device's hash chain (`chain`), and the read aliases that fold loom's
//! older event types as weft ops (`alias`).

pub mod alias;
pub mod cache;
pub mod chain;
pub mod fold;
pub mod hlc;
pub mod hub;
pub mod id;
pub mod jcs;
pub mod local;
pub mod refs;
pub mod registry;
pub mod schema;
pub mod verdict;
