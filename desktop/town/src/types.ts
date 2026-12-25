// The room map's wire shapes, as loom's `room.snapshot`, `room.events` and `room.desk.*` return them
// (`ops::near::view`); the app passes them through its bridge unchanged. Fields the office doesn't read are left out.

/** A desk's place on the floor, in metres. */
export interface Desk {
  x: number;
  z: number;
  pinned: boolean;
}

/** A desk spot of the floor's lot grid (pitch 6.6 m). */
export interface Spot {
  x: number;
  z: number;
  taken_by?: string;
}

export interface PairSources {
  requests: number;
  messages: number;
  items: number;
  files: number;
  overlaps: number;
  repos: number;
}

/** What ties two sessions: w is 0 to 1. */
export interface Pair {
  a: string;
  b: string;
  w: number;
  score: number;
  sources: PairSources;
}

/** A member as the map reads it: `room who` with runtime, plain-words action, desk, nearness and owner asks.
 *  A subagent has `parent`, its session's handle. */
export interface MapMember {
  handle: string;
  session_id: string;
  parent?: string;
  kind: string;
  status: string;
  since?: string;
  last_seen_at: string;
  is_orchestrator: boolean;
  work: string[];
  waiting_on: string[];
  owes: string[];
  unread: number;
  claims: number;
  runtime?: string;
  action?: string;
  action_at?: string;
  desk?: Desk;
  near?: string[];
  /** A session's open questions for the owner, its subagents' included. */
  needs_you?: number;
}

export interface Supervisor {
  session_id: string;
  handle: string;
  since: string;
  until?: string;
  by: string;
  why?: string;
}

/** A pinned desk of a session not in the room: its lot stays taken until the pin lapses. */
export interface AwayDesk {
  handle: string;
  desk: Desk;
  seen_at?: string;
}

export interface Snapshot {
  me: string | null;
  members: MapMember[];
  supervisor?: Supervisor;
  spots: Spot[];
  away?: AwayDesk[];
  pairs: Pair[];
  /** The newest event seq: the feed's first `since_seq`. */
  seq: number;
  /** The owner's id: a message to the owner names it in `to`. */
  owner: string;
}

export type MsgKind = 'fyi' | 'request' | 'reply' | 'handoff' | 'ack';

export type RoomEventKind =
  | 'msg.sent'
  | 'run.started'
  | 'run.ended'
  | 'run.lost'
  | 'session.started'
  | 'session.ended'
  | 'session.named'
  | 'room.desk_placed'
  | 'room.desk_pinned'
  | 'room.desk_unpinned'
  /** A question for the owner opened, was answered or closed: the snapshot's counts changed. */
  | 'needs_you';

export interface RoomEvent {
  seq: number;
  at: string;
  kind: RoomEventKind | string;
  who?: string;
  to?: string;
  id?: string;
  msg_kind?: MsgKind;
  /** A message's first 80 characters. */
  text?: string;
  desk?: Desk;
  /** On `room.desk_pinned`: the desk that made way, and where it went. */
  swapped?: { handle: string; desk: Desk };
  /** Why loom placed or unpinned a desk: a first desk, a move nearer its peers, or a lapsed pin. */
  why?: 'new' | 'nearer' | 'lapsed';
}

/** A session's turn state now. */
export interface Presence {
  handle: string;
  status: string;
  since?: string;
}

export interface Feed {
  events: RoomEvent[];
  next_seq: number;
  presence: Presence[];
  /** `since_seq` was past the newest event: read the snapshot again. */
  reset?: boolean;
}

export interface Pinned {
  handle: string;
  desk: Desk;
  swapped?: { handle: string; desk: Desk };
}
