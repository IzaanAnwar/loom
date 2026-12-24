// loom's town feed as the page reads it: `town.snapshot` and `town.next {cursor}`. Every number here comes from
// loom; the page draws, it never counts. The shapes follow the town architecture (§2.2) until loom's contract
// for these operations lands, and are kept in step with it.

export type ResidentKind = 'owner' | 'session' | 'helper' | 'teammate' | 'guest';

/** How a resident is doing, as loom derives it from run and session facts. */
export type ResidentStatus = 'busy' | 'idle' | 'resting' | 'waiting' | 'limited' | 'dark' | 'parked';

export interface Lot {
  x: number;
  z: number;
  pinned: boolean;
}

export interface ResidentView {
  id: string;
  kind: ResidentKind;
  /** The given name, unique among the living ("Mika"). */
  name: string;
  full_name?: string;
  role?: string;
  runtime?: string;
  /** A helper's session. */
  parent?: string;
  district: string;
  /** A session's home lot, in world metres. */
  lot?: Lot;
  /** A helper's seat at its session's workshop, 0 up. */
  seat?: number;
  status: ResidentStatus;
  since?: string;
  action?: string;
  action_at?: string;
  /** The item it works on. */
  work?: string;
  /** Questions it and its helpers have open for the owner. */
  needs_you?: number;
  /** Letters waiting for it. */
  unread?: number;
  /** The roadblock that stops it, by id. */
  block?: string;
  look_seed?: number;
}

export interface DistrictView {
  id: string;
  name: string;
  hue: string;
  /** Its centre, placed by loom. */
  x: number;
  z: number;
  /** How many homes its street has room for. */
  lots: number;
  /** Items in prod this month (a floor each), in review (a crate on the crane), landed overnight. */
  shipped: number;
  review: number;
  landed: number;
}

export interface Clear {
  label: string;
  /** An existing loom operation and its arguments. */
  op: string;
  args: Record<string, unknown>;
  act: 'ordinary' | 'prod' | 'merge';
  effect?: string;
}

export interface BlockView {
  id: string;
  kind: string;
  title: string;
  /** Who it stops now, by resident id. */
  stops: string[];
  holder?: string;
  caused_by?: string;
  since: string;
  severity: 'stops' | 'slows';
  blast: { residents: number; resident_minutes: number };
  /** Where its barrier stands: a district, or the town gate. */
  district?: string;
  clears: Clear[];
}

export interface PlaqueView {
  id: string;
  name: string;
  role: string;
  of?: string;
  from: string;
  to: string;
  built: string;
}

/** The headline numbers, each loom's own. */
export interface Summary {
  homes: number;
  helpers: number;
  need_you: number;
  ideas: number;
  laws: number;
  plaques: number;
  yard: number;
  disk_free_gb?: number;
  /** The plaza board: the last message to everyone. */
  everyone?: { from: string; text: string; at: string };
}

/** Opaque to the page: it sends back the last one loom gave. */
export interface TownCursor {
  epoch: string;
  seq: number;
  tick?: number;
  v: number;
}

export interface TownSnapshot {
  cursor: TownCursor;
  /** The owner's local clock line, as loom reads it ("Thu 24 Dec · 10:30"). */
  clock: string;
  summary: Summary;
  districts: DistrictView[];
  residents: ResidentView[];
  blocks: BlockView[];
  plaques: PlaqueView[];
}

export type Cue =
  | { k: 'talk'; from: string; to: string; id: string; text: string }
  | { k: 'ring'; from: string; id: string; text: string }
  | { k: 'arrive' | 'leave'; who: string }
  | { k: 'shipped'; who: string; pr: string }
  | { k: 'cleared'; block: string; by: string };

export type TownOp =
  | { op: 'res+'; r: ResidentView }
  | { op: 'res~'; id: string; f: Partial<ResidentView> }
  | { op: 'res-'; id: string; why: 'parked' | 'retired' }
  | { op: 'lot'; id: string; district: string; x: number; z: number; pinned: boolean }
  | { op: 'dist'; d: DistrictView }
  | { op: 'blk+'; b: BlockView }
  | { op: 'blk~'; id: string; f: Partial<BlockView> }
  | { op: 'blk-'; id: string; why: string }
  | { op: 'sum'; s: Partial<Summary> }
  | { op: 'plaque'; p: PlaqueView }
  | { op: 'cue'; c: Cue };

export interface TownDelta {
  cursor: TownCursor;
  ops: TownOp[];
  /** The cursor was too old or the database changed: start again from this snapshot. */
  resync?: TownSnapshot;
  /** Cues coalesced away under load. */
  dropped?: { cues: number };
}
