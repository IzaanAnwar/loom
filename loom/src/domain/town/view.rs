//! The town as the page reads it: the snapshot, the delta and every view in them (CONTRACT.md, "The town").

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::clock::Ts;

/// The protocol version a cursor carries; another one gets a resync.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub epoch: String,
    pub seq: i64,
    pub tick: u64,
    pub v: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResidentKind {
    Owner,
    Session,
    Helper,
    Teammate,
    Guest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Busy,
    Idle,
    Resting,
    Waiting,
    Limited,
    Dark,
    Parked,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lot {
    pub x: f64,
    pub z: f64,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResidentView {
    pub id: String,
    pub kind: ResidentKind,
    pub name: String,
    pub full_name: String,
    pub handle: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub district: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lot: Option<Lot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<u32>,
    pub status: Status,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// When that action began, in epoch seconds: the page writes its age.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_you: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub letters: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<String>,
    pub look_seed: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DistrictView {
    pub id: String,
    pub name: String,
    pub hue: String,
    pub x: f64,
    pub z: f64,
    pub pinned: bool,
    pub lots: u32,
    pub shipped: u32,
    pub review: u32,
    pub landed: u32,
    /// The newest items behind the counts: those in review, then those shipped this month, at most
    /// `DISTRICT_ITEMS` of each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<DistrictItem>,
    /// When someone last worked on the repo, and who.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<LastWork>,
}

/// One item of a district's tower: a floor shipped, or a crate on the crane while in review.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DistrictItem {
    pub id: String,
    pub title: String,
    /// `shipped` or `review`.
    pub state: String,
    pub at: Ts,
}

/// The last work in a repo: when, on which item, and the session that ran it when one did.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LastWork {
    pub at: Ts,
    pub item: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// At most this many items of each kind travel with a district.
pub const DISTRICT_ITEMS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockKind {
    Ask,
    Gate,
    Disk,
    Slot,
    Lock,
    Ci,
    Hold,
    Limit,
    Reach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Stops,
    Slows,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Blast {
    /// The residents it stops, downstream included, each once.
    pub residents: u32,
    /// The stops summed over its chain: a resident stopped by two blocks counts twice.
    pub stopped: u32,
    /// When the loss began on average, in epoch seconds, so the loss is `stopped × (now − since)`.
    pub since: i64,
}

impl Blast {
    /// The resident-minutes lost by `now`.
    pub fn resident_minutes(&self, now: Ts) -> u32 {
        (self.stopped as i64 * (now.unix_ms().div_euclid(1000) - self.since).max(0) / 60) as u32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Clearer {
    Owner,
    Holder,
    Anyone,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clear {
    pub label: String,
    pub op: String,
    pub args: Value,
    pub act: String,
    pub proof: bool,
    pub who: Clearer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effect: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BlockView {
    pub id: String,
    pub kind: BlockKind,
    pub title: String,
    pub stops: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caused_by: Option<String>,
    pub root: String,
    pub since: Ts,
    pub severity: Severity,
    pub blast: Blast,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub district: Option<String>,
    pub facts: Vec<i64>,
    pub clears: Vec<Clear>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LetterState {
    Queued,
    Offered,
    Confirmed,
    Answered,
    Held,
    Parked,
    Proxied,
    Returned,
}

impl LetterState {
    pub fn as_str(self) -> &'static str {
        match self {
            LetterState::Queued => "queued",
            LetterState::Offered => "offered",
            LetterState::Confirmed => "confirmed",
            LetterState::Answered => "answered",
            LetterState::Held => "held",
            LetterState::Parked => "parked",
            LetterState::Proxied => "proxied",
            LetterState::Returned => "returned",
        }
    }

    pub fn parse(s: &str) -> Option<LetterState> {
        [
            LetterState::Queued,
            LetterState::Offered,
            LetterState::Confirmed,
            LetterState::Answered,
            LetterState::Held,
            LetterState::Parked,
            LetterState::Proxied,
            LetterState::Returned,
        ]
        .into_iter()
        .find(|x| x.as_str() == s)
    }

    /// Settled: it is in the recipient's context, or answered.
    pub fn settled(self) -> bool {
        matches!(self, LetterState::Confirmed | LetterState::Answered)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LetterView {
    pub id: String,
    pub to: String,
    pub from: String,
    pub state: LetterState,
    pub at: Ts,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub wakes: Vec<String>,
    pub turns: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RoutePlan {
    pub to: String,
    pub path: Vec<LetterState>,
    pub wakes: Vec<String>,
    pub turns: u32,
    pub note: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaqueView {
    pub id: String,
    pub name: String,
    pub full_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub of: Option<String>,
    pub from: Ts,
    pub to: Ts,
    pub prs: u32,
    pub items: u32,
    pub built: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LawView {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub made_at: Ts,
    pub uses: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_used: Option<Ts>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked_at: Option<Ts>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Throttle {
    pub on: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<Ts>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Builders {
    pub live: u32,
    pub limit: u32,
    pub queued: u32,
    /// The owner's builder ceiling, when one is set; without one the machine's room is the limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ceiling: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct YardBudget {
    pub slots: u32,
    pub used: u32,
    /// Builder-minutes plot agents ran in the last day; the page draws the share.
    pub spent: i64,
    pub budget: i64,
    /// When the oldest counted run leaves the day and `spent` drops.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_drop_at: Option<Ts>,
    pub push: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct HallView {
    pub laws: Vec<LawView>,
    pub throttle: Throttle,
    pub builders: Builders,
    pub yard: YardBudget,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlotView {
    pub id: String,
    pub repo: String,
    pub branch: String,
    pub by: String,
    pub opened_at: Ts,
    pub expires_at: Ts,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Everyone {
    pub from: String,
    pub text: String,
    pub at: Ts,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub homes: u32,
    pub helpers: u32,
    pub need_you: u32,
    pub letters: u32,
    pub laws: u32,
    pub plaques: u32,
    pub yard: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_free_gb: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub everyone: Option<Everyone>,
    pub light: Light,
}

/// The town's light from the owner's local hour; it changes four times a day.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Light {
    Night,
    Dawn,
    #[default]
    Day,
    Dusk,
}

/// The town at one moment, keyed for diffing; `Snapshot` is it in the page's shape.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub summary: Summary,
    pub districts: BTreeMap<String, DistrictView>,
    pub residents: BTreeMap<String, ResidentView>,
    pub blocks: BTreeMap<String, BlockView>,
    /// Keyed by (letter, recipient).
    pub letters: BTreeMap<(String, String), LetterView>,
    pub plaques: BTreeMap<String, PlaqueView>,
    pub hall: HallView,
    pub yard: BTreeMap<String, PlotView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub cursor: Cursor,
    pub summary: Summary,
    pub districts: Vec<DistrictView>,
    pub residents: Vec<ResidentView>,
    pub blocks: Vec<BlockView>,
    pub letters: Vec<LetterView>,
    pub plaques: Vec<PlaqueView>,
    pub hall: HallView,
    pub yard: Vec<PlotView>,
}

impl State {
    pub fn snapshot(&self, cursor: Cursor) -> Snapshot {
        let mut plaques: Vec<PlaqueView> = self.plaques.values().cloned().collect();
        plaques.sort_by(|a, b| b.to.cmp(&a.to).then(a.id.cmp(&b.id)));
        Snapshot {
            cursor,
            summary: self.summary.clone(),
            districts: self.districts.values().cloned().collect(),
            residents: self.residents.values().cloned().collect(),
            blocks: self.blocks.values().cloned().collect(),
            letters: self.letters.values().cloned().collect(),
            plaques,
            hall: self.hall.clone(),
            yard: self.yard.values().cloned().collect(),
        }
    }
}

impl Snapshot {
    /// The town a page holds after this snapshot, as the core keys it.
    pub fn state(&self) -> State {
        State {
            summary: self.summary.clone(),
            districts: self.districts.iter().map(|d| (d.id.clone(), d.clone())).collect(),
            residents: self.residents.iter().map(|r| (r.id.clone(), r.clone())).collect(),
            blocks: self.blocks.iter().map(|b| (b.id.clone(), b.clone())).collect(),
            letters: self.letters.iter().map(|l| ((l.id.clone(), l.to.clone()), l.clone())).collect(),
            plaques: self.plaques.iter().map(|p| (p.id.clone(), p.clone())).collect(),
            hall: self.hall.clone(),
            yard: self.yard.iter().map(|p| (p.id.clone(), p.clone())).collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "k", rename_all = "snake_case")]
pub enum Cue {
    Talk { from: String, to: String, id: String, kind: String, text: String },
    Ring { from: String, id: String, text: String },
    Arrive { who: String },
    Leave { who: String },
    Shipped { who: String, pr: String },
    Cleared { block: String, by: String },
}

impl Cue {
    /// The resident a cue is about: the bubble cap is one per sender.
    pub fn sender(&self) -> &str {
        match self {
            Cue::Talk { from, .. } | Cue::Ring { from, .. } => from,
            Cue::Arrive { who } | Cue::Leave { who } | Cue::Shipped { who, .. } => who,
            Cue::Cleared { by, .. } => by,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gone {
    Retired,
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ended {
    Cleared,
    Resolved,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op")]
pub enum Op {
    #[serde(rename = "res+")]
    ResAdd { r: Box<ResidentView> },
    #[serde(rename = "res~")]
    ResPatch { id: String, f: serde_json::Map<String, Value> },
    #[serde(rename = "res-")]
    ResDel { id: String, why: Gone },
    /// A home moved, or (`x` and `z` null) has no lot now.
    #[serde(rename = "lot")]
    Lot { id: String, district: String, x: Option<f64>, z: Option<f64>, pinned: bool },
    #[serde(rename = "dist")]
    Dist { d: DistrictView },
    #[serde(rename = "dist-")]
    DistDel { id: String },
    #[serde(rename = "blk+")]
    BlkAdd { b: Box<BlockView> },
    #[serde(rename = "blk~")]
    BlkPatch { id: String, f: serde_json::Map<String, Value> },
    #[serde(rename = "blk-")]
    BlkDel { id: String, why: Ended },
    #[serde(rename = "mail")]
    Mail { m: LetterView },
    /// A letter that left the town: settled long enough, or past the week a waiting letter stays.
    #[serde(rename = "mail-")]
    MailDel { id: String, to: String },
    #[serde(rename = "sum")]
    Sum { s: serde_json::Map<String, Value> },
    #[serde(rename = "plaque")]
    Plaque { p: PlaqueView },
    /// A plaque past the newest the lane shows.
    #[serde(rename = "plaque-")]
    PlaqueDel { id: String },
    #[serde(rename = "hall")]
    Hall { h: HallView },
    #[serde(rename = "yard")]
    Yard { p: PlotView },
    /// A plot closed more than a day ago.
    #[serde(rename = "yard-")]
    YardDel { id: String },
    #[serde(rename = "cue")]
    Cue { c: Cue },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dropped {
    pub cues: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delta {
    pub cursor: Cursor,
    pub ops: Vec<Op>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resync: Option<Box<Snapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dropped: Option<Dropped>,
}
