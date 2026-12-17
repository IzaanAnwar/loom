//! Weft 1 (CER-859): typed shared work state for people and agent sessions. The spec is
//! `briefs/reports/cer-859/spec.md`; the byte, verdict and cache contract is `week1-contracts.md` §2.
//!
//! A0, the hub fold and cache: record bytes and identity (`jcs`, `id`, `hlc`), the op registry, verdicts and stamps,
//! the hub's judging fold over the object folds (`hub`, `fold`) and the device cache with its outbox (`cache`).

pub mod cache;
pub mod fold;
pub mod hlc;
pub mod hub;
pub mod id;
pub mod jcs;
pub mod registry;
pub mod verdict;
