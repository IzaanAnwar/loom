//! The seven extension traits of `loom_vcs_core::ext` (design §3.2, rev 3), mirrored so Weft's packages build
//! against them before the crate is a dependency. Their types are the smallest that carry what the contracts name;
//! the crate's own types replace them at the engine checkpoint.

use std::collections::BTreeMap;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use super::ids::{ChangeId, Epoch, OpId, WcId};

/// A trait call that failed. E1: for sync, publish, move, land, credentials, signing and secret scanning, an
/// error refuses the operation; nothing proceeds on "unknown".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtError(pub String);

/// The caller's authenticated token for one API call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerToken(pub String);

/// Who acts: the Weft principal, its sponsor and the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub principal: String,
    pub sponsor: Option<String>,
    pub device: String,
}

/// The operation kinds attributes are stored for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpKind {
    Snapshot,
    Describe,
    New,
    Rebase,
    Publish,
    Other(String),
}

/// A repository, `owner/name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RepoId(pub String);

/// A person, `person:<name>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PersonId(pub String);

/// The author and committer identity of a commit (never an agent's).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

pub trait Provenance: Send + std::marker::Sync {
    /// Who is acting for this API call; once per call, from the caller's token.
    fn actor(&self, caller: &CallerToken) -> Result<Actor, ExtError>;
    /// Attributes stored on the operation and the native commit, never exported to git. Local (E2).
    fn attributes(&self, actor: &Actor, op: &OpKind) -> BTreeMap<String, String>;
    /// The person whose identity authors and signs commits for this repo.
    fn author(&self, actor: &Actor, repo: &RepoId) -> Result<Identity, ExtError>;
}

/// A held working-copy lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub wc: WcId,
    pub epoch: Epoch,
    pub holder: Actor,
    /// Milliseconds since the Unix epoch, on the authority's clock (Weft's `hub_at`).
    pub until: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseError {
    /// Another holder has it; its epoch.
    Held(Epoch),
    /// This lease was superseded by a newer epoch.
    Fenced(Epoch),
    /// The authority can't be reached: offline. Never for `cached_epoch`.
    Unreachable,
    Other(String),
}

/// A change the authority pushed: a lease moved to a new epoch, or was revoked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseChange {
    Moved { wc: WcId, epoch: Epoch },
    Revoked { wc: WcId, epoch: Epoch },
}

pub trait Leases: Send + std::marker::Sync {
    /// One writer per working copy; returns the lease with its epoch. Needs the authority.
    fn acquire(&self, wc: &WcId, actor: &Actor, ttl: Duration) -> Result<Lease, LeaseError>;
    fn renew(&self, lease: &Lease) -> Result<Lease, LeaseError>;
    fn release(&self, lease: &Lease) -> Result<(), LeaseError>;
    /// A fresh check against the authority; only for sync, publish, move and land (E3).
    fn check_fresh(&self, lease: &Lease) -> Result<bool, LeaseError>;
    /// The last epoch this device knows. Never blocks, never fails offline (E2).
    fn cached_epoch(&self, wc: &WcId) -> Option<Epoch>;
    /// Revocations and moves pushed by the authority.
    fn watch(&self) -> Receiver<LeaseChange>;
}

/// What Forge reads of a change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeInfo {
    pub change: ChangeId,
    pub description: String,
    /// The claimed Weft item, when there is one (`weft:work/itm_…`).
    pub work: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrText {
    pub title: String,
    pub body: String,
}

/// A pull request, `owner/name#n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRef(pub String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeStyle {
    Squash,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandHandle(pub String);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandState {
    Waiting,
    Landed { sha: String },
    Failed { why: String },
}

/// A diff to scan before a push.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRef {
    pub repo: RepoId,
    pub from: OpId,
    pub to: OpId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanResult {
    /// Each finding: path, line and rule. Any finding refuses the push.
    pub findings: Vec<(String, u32, String)>,
}

pub trait Forge: Send + std::marker::Sync {
    /// The branch name for a change's first publish (loom: from the claimed item); `taken` says which exist.
    fn branch_name(&self, change: &ChangeInfo, taken: &dyn Fn(&str) -> bool) -> String;
    /// PR title and body (loom: its template, `Work: CER-n`).
    fn pr_text(&self, change: &ChangeInfo) -> PrText;
    /// Starts landing a PR and returns at once; completion arrives as an event.
    fn land(&self, pr: &PrRef, style: MergeStyle) -> Result<LandHandle, ExtError>;
    fn land_status(&self, h: &LandHandle) -> Result<LandState, ExtError>;
    fn secret_scan(&self, diff: &DiffRef) -> Result<ScanResult, ExtError>;
}

/// Held while exclusive heavy work runs; dropping it releases the lock.
pub struct HeavyGuard(pub Box<dyn Send>);

pub trait Resources: Send + std::marker::Sync {
    /// Exclusive heavy work (seed builds, cache warm-ups). loom: `loom lock run heavy`.
    fn heavy(&self, what: &str) -> Result<HeavyGuard, ExtError>;
    /// Free-disk floor in bytes below which new copies, seeds and archives are refused.
    fn disk_floor(&self) -> u64;
}

/// A sealed segment bundle: encrypted to the person's own devices only (E4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedBundle {
    pub id: String,
    pub person: PersonId,
    pub recipients: Vec<DeviceKey>,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleRef {
    pub id: String,
    pub size: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SyncCursor(pub u64);

/// A device's sealing key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceKey {
    pub device: String,
    pub public: [u8; 32],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    /// A recipient that is not one of the person's own enrolled devices (E4).
    NotOwnDevice(String),
    Unreachable,
    Other(String),
}

pub trait Sync: Send + std::marker::Sync {
    /// Ships a bundle to the person's other devices. Idempotent by bundle id.
    fn put(&self, bundle: SealedBundle) -> Result<BundleRef, SyncError>;
    fn list(&self, since: SyncCursor) -> Result<Vec<BundleRef>, SyncError>;
    fn get(&self, r: &BundleRef) -> Result<SealedBundle, SyncError>;
    /// The devices a bundle may be sealed to: only the person's own enrolled devices.
    fn recipients(&self, person: &PersonId) -> Result<Vec<DeviceKey>, SyncError>;
}

/// One API call Policy decides on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiCall {
    pub method: String,
    pub object: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSets {
    pub read: Vec<String>,
    pub write: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxSpec {
    pub argv: Vec<String>,
    pub cwd: String,
    pub sets: SandboxSets,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutput {
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRequest {
    pub repo: RepoId,
    /// `fetch`, `push`, `lfs` or `api`.
    pub operation: String,
}

/// A credential for one remote operation; never written to disk, never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Credential(pub String);

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential(***)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigKind {
    Gpg,
    Ssh,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature(pub Vec<u8>);

/// What Policy reads of a working copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WcInfo {
    pub wc: WcId,
    pub repo: RepoId,
    pub root: String,
}

pub trait Policy: Send + std::marker::Sync {
    /// Whether this caller may call this method on this object now.
    fn authorize(&self, actor: &Actor, call: &ApiCall) -> Decision;
    /// Runs a command in a sandbox with exactly these read and write sets.
    fn run_sandboxed(&self, spec: SandboxSpec) -> Result<RunOutput, ExtError>;
    fn credential(&self, req: CredentialRequest) -> Result<Credential, ExtError>;
    /// Signs as the person, matching the repo's protection rules.
    fn sign(&self, person: &PersonId, kind: SigKind, payload: &[u8]) -> Result<Signature, ExtError>;
    fn sandbox_sets(&self, wc: &WcInfo) -> SandboxSets;
}

/// One event of loom vcs's outbox, after its operation committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcsEvent {
    pub op: OpId,
    /// Its index within the operation: `(op, index)` is the idempotency key.
    pub index: u32,
    pub kind: String,
    pub data: serde_json::Value,
}

pub trait Events: Send + std::marker::Sync {
    /// Called by the outbox after an operation commits; idempotent by `(op id, event index)`.
    fn emit(&self, event: VcsEvent) -> Result<(), ExtError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_credential_never_prints_its_value() {
        assert_eq!(format!("{:?}", Credential("ghs_secret".into())), "Credential(***)");
    }

    /// The traits are object safe: loom's node holds them as `dyn`.
    #[test]
    fn the_traits_are_object_safe() {
        type All<'a> = (
            &'a dyn Provenance,
            &'a dyn Leases,
            &'a dyn Forge,
            &'a dyn Resources,
            &'a dyn Sync,
            &'a dyn Policy,
            &'a dyn Events,
        );
        let none: Option<All> = None;
        assert!(none.is_none());
    }
}
