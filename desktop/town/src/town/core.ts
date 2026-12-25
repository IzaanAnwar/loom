// The town's types as loom's core sends them, copied from loom/CONTRACT.md ("The town (desktop)") by
// scripts/core-types.mjs. Do not edit: change the contract and run the script.
export type TownCursor = { epoch: string; seq: number; tick: number; v: number };
// epoch: this database's first event and this core's start; another one means resync. seq: the newest event folded in.
// tick: the core's op counter. v: the protocol version (1).

export type TownSnapshot = {
  cursor: TownCursor;
  summary: Summary;              // no clock: the page keeps its own from the device
  districts: DistrictView[];
  residents: ResidentView[];     // the living and the parked; the retired are plaques
  blocks: BlockView[];
  letters: LetterView[];         // the last day's letters not settled, and those settled in the last 15 minutes
  plaques: PlaqueView[];         // the newest 200
  hall: HallView;
  yard: PlotView[];
};

export type TownDelta = {
  cursor: TownCursor;
  ops: TownOp[];
  resync?: TownSnapshot;         // the cursor's epoch changed or it fell behind the core's ring: start again
  dropped?: { cues: number };    // cues coalesced away under load ("+14 messages")
};

export type Patch<T> = { [K in keyof T]?: T[K] | null };      // the fields that changed; null: the field is gone

export type TownOp =
  | { op: 'res+'; r: ResidentView }                       // born, resumed, or came into view
  | { op: 'res~'; id: string; f: Patch<ResidentView> }    // fields that changed, merged field by field
  | { op: 'res-'; id: string; why: 'retired' | 'gone' }   // retired (a plaque follows) or out of view
  | { op: 'lot'; id: string; district: string; x: number | null; z: number | null; pinned: boolean } // null: no lot
  | { op: 'dist'; d: DistrictView }
  | { op: 'dist-'; id: string }
  | { op: 'blk+'; b: BlockView }
  | { op: 'blk~'; id: string; f: Patch<BlockView> }
  | { op: 'blk-'; id: string; why: 'cleared' | 'resolved' }
  | { op: 'mail'; m: LetterView }                         // a letter's state changed
  | { op: 'mail-'; id: string; to: string }               // a letter left the town (settled, or out of its window)
  | { op: 'sum'; s: Patch<Summary> }
  | { op: 'plaque'; p: PlaqueView }
  | { op: 'plaque-'; id: string }                         // past the newest 200
  | { op: 'hall'; h: HallView }
  | { op: 'yard'; p: PlotView }
  | { op: 'yard-'; id: string }                           // closed more than a day ago
  | { op: 'cue'; c: Cue };                                // acted out once, never state

export type Cue =                       // perishable: a cue older than 5 s when read is dropped and counted
  | { k: 'talk'; from: string; to: string; id: string; kind: string; text: string } // ≤ 80 chars, masked
  | { k: 'ring'; from: string; id: string; text: string }                          // a letter to everyone
  | { k: 'arrive' | 'leave'; who: string }
  | { k: 'shipped'; who: string; pr: string }
  | { k: 'cleared'; block: string; by: string };

export type ResidentKind = 'owner' | 'session' | 'helper' | 'teammate' | 'guest';
export type ResidentStatus = 'busy' | 'idle' | 'resting' | 'waiting' | 'limited' | 'dark' | 'parked';

export type ResidentView = {
  id: string;                    // "a_<agent id>" for a helper, "s_<session id>" for a session: fixed for life
  kind: ResidentKind;
  name: string;                  // the given name, unique among the living ("Mika")
  full_name: string;             // never reused ("Mika Okafor"); a session's is its name
  handle: string;                // the address messages use: "Haru", "Haru/builder-22" (kept forever as an alias)
  role?: string;                 // builder | reviewer | research | qa | designer | explore | agent
  runtime?: string;              // claude | codex
  parent?: string;               // a helper's session, by resident id
  district: string;              // a DistrictView id; a helper's is its session's
  lot?: { x: number; z: number; pinned: boolean };  // a session's home, world metres, snapped to a lot
  seat?: number;                 // a helper's bench at its session's workshop, 0 up, by arrival
  status: ResidentStatus;
  since?: string;
  action?: string;               // its last tool call in plain words, never its age ("ran the tests")
  action_at?: number;            // when that began, epoch seconds: the page writes "1 min ago"
  work?: string;                 // the item it works on
  needs_you?: number;            // a session's open questions for the owner, its helpers' included; loom's count
  letters?: number;              // letters for it not yet confirmed
  block?: string;                // the roadblock that stops it, by id
  look_seed: number;             // hash of full_name: hair, accessory, colours
};

export type DistrictView = {
  id: string;                    // the repo key ("loom")
  name: string;
  hue: string;                   // "#rrggbb", fixed per id
  x: number; z: number;          // its centre, placed by loom; the owner may pin it
  pinned: boolean;
  lots: number;                  // homes its street has room for
  shipped: number;               // items in prod in the last 30 days: a floor each
  review: number;                // items in review: a crate each
  landed: number;                // items that reached prod since the owner was last here
  items?: DistrictItem[];        // the newest in review, then the newest shipped: at most 12 of each
  last?: LastWork;               // the last work in the repo
};

export type DistrictItem = { id: string; title: string; state: 'shipped' | 'review'; at: string };
export type LastWork = {
  at: string;                    // the item's last change, or its newest run's last sign of life if later
  item: string;
  by?: string;                   // the town name of that run's session
};

export type BlockKind = 'ask' | 'gate' | 'disk' | 'slot' | 'lock' | 'ci' | 'hold' | 'limit' | 'reach';
export type BlockView = {
  id: string;                    // stable from its cause: "disk", "slot:builders", "lock:heavy", "ask:D-12", ...
  kind: BlockKind;
  title: string;                 // loom's words ("Builders wait for disk · 3.2 GB free · 2 waiting")
  stops: string[];               // resident ids it stops now
  holder?: string;               // who holds the resource, by resident id
  caused_by?: string;            // the block its holder is in: a chain to the root
  root: string;                  // the chain's root block id (itself when none)
  since: string;
  severity: 'stops' | 'slows';
  blast: { residents: number; stopped: number; since: number };  // this block and all it causes downstream
  // residents: each once. stopped: stops summed over the chain. since: their mean start, epoch seconds.
  // The page shows resident-minutes as stopped × (now − since) / 60, so the core sends nothing as they grow.
  district?: string;             // where its barrier stands; none means the town gate
  facts: number[];               // event seqs that prove it
  clears: Clear[];               // the root's clear first
};

export type Clear = {
  label: string;
  op: string;                    // an existing desktop operation
  args: Record<string, unknown>;
  act: 'ordinary' | 'prod' | 'merge' | 'money' | 'secret' | 'delete' | 'grant' | 'owner_identity';
  proof: boolean;                // Touch ID will be asked
  who: 'owner' | 'holder' | 'anyone';
  effect?: string;
};

export type LetterState = 'queued' | 'offered' | 'confirmed' | 'answered' | 'held' | 'parked' | 'proxied' | 'returned';
export type LetterView = {
  id: string;                    // M-n
  to: string;                    // the recipient, by resident id
  from: string;                  // resident id, or "owner"
  state: LetterState;
  at: string;                    // when it reached this state
  via?: string;                  // "after its Edit call", "through Haru", "at its next prompt"
  text: string;                  // ≤ 80 chars, masked
};

export type RoutePlan = {
  to: string;                    // resident id
  path: LetterState[];           // the states it will pass
  wakes: string[];               // residents it would wake (a turn each)
  turns: number;                 // model turns the send costs
  note: string;                  // "at its next tool call"; "Codex sessions read mail at their next prompt"
  choices?: { id: string; label: string; wakes: string[]; turns: number }[];  // reserved: none are offered yet
};

export type PlaqueView = {
  id: string;                    // the resident id
  name: string; full_name: string;
  role?: string;
  of?: string;                   // its session's name
  from: string; to: string;      // born, retired
  prs: number;                   // PRs merged from its runs
  items: number;                 // items done that its runs worked on
  built: string;                 // loom's line from those facts ("ACME-7 disk floors · 3 PRs merged")
};
export type PlaqueDetail = PlaqueView & {
  runs: { id: string; work?: string; started: string; ended?: string; outcome?: string }[];
  merged: { url: string; title: string; at: string }[];
  done: { id: string; title: string; at: string }[];
  letters: LetterView[];         // mail left on the plaque
};

export type HallView = {
  laws: LawView[];               // standing laws first, revoked ones last
  throttle: { on: boolean; until?: string };
  builders: { live: number; limit: number; queued: number; ceiling?: number };  // ceiling: the owner's, when set
  yard: {
    slots: number; used: number;
    spent: number;               // builder-minutes plot agents ran, for runs last seen in the last day
    budget: number;              // the minutes the yard may spend in a day (72); the page draws spent / budget
    next_drop_at?: string;       // when the oldest counted run leaves the day and spent drops
    push: boolean;
  };
};

export type LawView = {
  id: string;                    // L-n
  kind: string;                  // the kind of ask it grants: "config:gh.repos@acme" or "config:guard.min_disk_gb"
  label: string;                 // loom's words for it
  made_at: string;
  uses: number;                  // receipts so far
  last_used?: string;
  revoked_at?: string;
};

export type PlotView = {
  id: string;                    // Y-n
  repo: string; branch: string;  // "yard/<name>/<slug>", local only
  by: string;                    // the agent's given name
  opened_at: string; expires_at: string;
  state: 'open' | 'archived' | 'promoted';  // an open plot reads as archived once its 72 h end
  work?: string;                 // the item it was promoted to
};

export type Summary = {
  homes: number; helpers: number;
  need_you: number;              // Needs you's count, the same as `needs_you.get`'s `count`
  letters: number;               // letters not yet confirmed
  laws: number;                  // standing laws; revoked ones are listed in the hall but not counted
  plaques: number; yard: number;
  disk_free_gb?: number;
  everyone?: { from: string; text: string; at: string };  // the last letter to everyone
  light: 'night' | 'dawn' | 'day' | 'dusk';  // from the owner's local hour (5, 8, 17, 20); sent when it changes
};
