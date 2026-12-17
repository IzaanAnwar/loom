//! loom vcs (CER-868) as Weft sees it: loom's mirror of `loom_vcs_core::ext`, the seven extension traits loom
//! implements on Weft (Provenance, Leases, Forge, Resources, Sync, Policy, Events), with their ids as strings. There
//! is no dependency on loom-vcs yet: these signatures follow `briefs/reports/cer-868/design.md` §3.2 and freeze at
//! loom-vcs's engine checkpoint (signatures) and M1 (semantics); the crate replaces this module then.
//!
//! The rules every implementation keeps (design §3.2):
//! - E1: a trait failure fails sync, publish, move, land, credentials, signing and secret scanning closed.
//! - E2: snapshots call only `Provenance::attributes` and `Leases::cached_epoch`, both local, under 50 ms, and
//!   always allowed offline.
//! - E3: fencing (`Leases::check_fresh`) runs only for `wc.synced`, publish, move and land.
//! - E4: Sync carries sealed segment bundles to the person's own devices only; the core checks again.
//! - Events reach Weft through an outbox, idempotent by `(op id, event index)`.

pub mod ext;
pub mod ids;
