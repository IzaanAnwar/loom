// The feed reducer: loom's snapshot and room events become the office's roommates and helpers, and each event
// becomes a cue the stage acts out (a walk, a bubble, an envelope, a raised hand). Pure: no three.js, no DOM.
import { hueOf, kindOf } from './look';
import { SAME_SPOT, HELPER_SEATS, dist } from './layout';
import type { AwayDesk, Desk, Feed, MapMember, Pair, RoomEvent, Snapshot, Spot } from './types';

/** A roommate that asked the owner something waits at the owner's door this long, even while busy. */
export const ASK_HOLD_MS = 8_000;
/** A roommate who just asked the owner waves this long. */
export const WAVE_MS = 1_500;
/** Idle this long, a roommate dozes at its desk. */
export const RESTING_MS = 30 * 60_000;
/** Quiet this long, a session is away: it has no character, only a count. */
export const AWAY_MS = 24 * 3_600_000;
const TICKER_LINES = 3;

export interface Helper {
  handle: string;
  /** The part after the session: `builder-3`. */
  name: string;
  kind: string;
  status: string;
  item?: string;
  action?: string;
  /** Its helper seat in the lot, 0 to 5. */
  seat: number;
}

export interface Mate {
  handle: string;
  session: string;
  hue: string;
  runtime?: string;
  status: string;
  since?: string;
  action?: string;
  work: string[];
  desk: Desk;
  near: string[];
  needsYou: number;
  /** When it last asked the owner something (ms), else -Infinity. */
  askedAt: number;
  helpers: Helper[];
}

export interface TickerLine {
  from: string;
  to?: string;
  text: string;
  /** A question for the owner: the ticker marks it. */
  toOwner?: boolean;
}

export interface Room {
  owner: string;
  seq: number;
  mates: Mate[];
  spots: Spot[];
  /** Pinned desks of sessions not in the room: their lots stay taken. */
  held: AwayDesk[];
  pairs: Pair[];
  away: number;
  ticker: TickerLine[];
}

export type Cue =
  | { kind: 'talk'; from: string; to: string; text: string }
  | { kind: 'say'; from: string; to?: string; text: string }
  | { kind: 'envelope'; from: string; to: string | null; owner?: boolean }
  | { kind: 'broadcast'; from: string; text: string }
  | { kind: 'ask'; from: string; text: string }
  | { kind: 'arrive'; helper: string }
  | { kind: 'leave'; helper: string }
  | { kind: 'status'; who: string }
  | { kind: 'desk'; who: string; from: Desk; to: Desk }
  | { kind: 'reload' };

/** How cues name the owner: envelopes from the owner come from "You". */
export const YOU = 'You';

const ms = (ts?: string) => (ts ? Date.parse(ts) : NaN);
const isAway = (m: MapMember, now: number) => m.status === 'quiet' && now - ms(m.last_seen_at) >= AWAY_MS;

function helperOf(m: MapMember, seat: number): Helper {
  const name = m.handle.slice(m.handle.indexOf('/') + 1);
  const kind = m.kind === 'session' || m.kind === 'other' ? kindOf(name) : m.kind;
  return { handle: m.handle, name, kind, status: m.status, item: m.work[0], action: m.action, seat };
}

/** The first helper seat nobody holds, or -1 when all six are taken. */
export function freeSeat(m: Mate): number {
  for (let i = 0; i < HELPER_SEATS; i++) if (!m.helpers.some((h) => h.seat === i)) return i;
  return -1;
}

/** The room as the snapshot has it. `prev` keeps each helper's seat and each roommate's last ask across reads. */
export function fromSnapshot(snap: Snapshot, now: number, prev?: Room): Room {
  const old = new Map(prev?.mates.map((m) => [m.handle, m]));
  const mates: Mate[] = [];
  let away = 0;
  for (const m of snap.members) {
    if (m.parent) continue;
    if (isAway(m, now)) {
      away++;
      continue;
    }
    if (!m.desk || m.kind === 'guest') continue;
    mates.push({
      handle: m.handle,
      session: m.session_id,
      hue: hueOf(m.handle),
      runtime: m.runtime,
      status: m.status,
      since: m.since,
      action: m.action,
      work: m.work,
      desk: { ...m.desk },
      near: m.near ?? [],
      needsYou: m.needs_you ?? 0,
      askedAt: old.get(m.handle)?.askedAt ?? -Infinity,
      helpers: [],
    });
  }
  const byHandle = new Map(mates.map((m) => [m.handle, m]));
  for (const m of snap.members) {
    const lead = m.parent ? byHandle.get(m.parent) : undefined;
    if (!lead) continue;
    const kept = old.get(lead.handle)?.helpers.find((h) => h.handle === m.handle)?.seat;
    const seat = kept !== undefined && !lead.helpers.some((h) => h.seat === kept) ? kept : freeSeat(lead);
    if (seat >= 0) lead.helpers.push(helperOf(m, seat));
  }
  const held = snap.away ?? [];
  const gone = held.filter((d) => !mates.some((m) => m.handle === d.handle)).length;
  return { owner: snap.owner, seq: snap.seq, mates, spots: snap.spots, held, pairs: snap.pairs, away: Math.max(away, gone), ticker: prev?.ticker ?? [] };
}

/** What changed between two reads of the room, as cues: helpers that came or went, desks that moved, status. */
export function diff(before: Room, after: Room): Cue[] {
  const cues: Cue[] = [];
  const old = new Map(before.mates.map((m) => [m.handle, m]));
  for (const m of after.mates) {
    const was = old.get(m.handle);
    if (!was) continue;
    if (dist(was.desk, m.desk) > 0.01) cues.push({ kind: 'desk', who: m.handle, from: was.desk, to: m.desk });
    if (was.status !== m.status) cues.push({ kind: 'status', who: m.handle });
    for (const h of m.helpers) {
      const had = was.helpers.find((x) => x.handle === h.handle);
      if (!had) cues.push({ kind: 'arrive', helper: h.handle });
      else if (had.status !== h.status) cues.push({ kind: 'status', who: h.handle });
    }
    for (const h of was.helpers) if (!m.helpers.some((x) => x.handle === h.handle)) cues.push({ kind: 'leave', helper: h.handle });
  }
  return cues;
}

export function mateOf(room: Room, handle: string | undefined): Mate | undefined {
  return handle ? room.mates.find((m) => m.handle === handle) : undefined;
}

/** The roommate a handle belongs to: itself, or a helper's session. */
export function leadOf(room: Room, handle: string | undefined): Mate | undefined {
  if (!handle) return undefined;
  return mateOf(room, handle) ?? mateOf(room, handle.split('/')[0]);
}

export function helperIn(room: Room, handle: string | undefined): { lead: Mate; helper: Helper } | undefined {
  const lead = leadOf(room, handle);
  const helper = lead?.helpers.find((h) => h.handle === handle);
  return lead && helper ? { lead, helper } : undefined;
}

/** Someone the office draws: a roommate or one of its helpers. */
const drawn = (room: Room, handle: string | undefined) => !!handle && (!!mateOf(room, handle) || !!helperIn(room, handle));

function tick(room: Room, line: TickerLine) {
  room.ticker = [line, ...room.ticker].slice(0, TICKER_LINES);
}

/** Moves a desk as loom does: the desk already at the new place takes the old place. `swapped` is where loom
 *  says that desk went; without it, a desk within 1.5 m of the new place goes to the old one. */
export function moveDesk(room: Room, who: string, to: Desk, swapped?: { handle: string; desk: Desk }): Cue[] {
  const m = mateOf(room, who);
  if (!m || (dist(m.desk, to) < 0.01 && m.desk.pinned === to.pinned)) return [];
  const from = m.desk;
  const cues: Cue[] = [];
  const other = swapped ? mateOf(room, swapped.handle) : room.mates.find((o) => o !== m && dist(o.desk, to) < SAME_SPOT);
  if (dist(from, to) > 0.01) cues.push({ kind: 'desk', who, from, to });
  m.desk = { ...to };
  if (other && other !== m) {
    const back = swapped ? { ...swapped.desk } : { x: from.x, z: from.z, pinned: other.desk.pinned };
    if (dist(other.desk, back) > 0.01) cues.push({ kind: 'desk', who: other.handle, from: other.desk, to: back });
    other.desk = back;
  }
  return cues;
}

function message(room: Room, e: RoomEvent, now: number): Cue[] {
  const text = e.text ?? '';
  const fromOwner = e.who === room.owner;
  const from = fromOwner ? YOU : (e.who ?? '');
  const to = e.to === room.owner ? YOU : e.to;
  tick(room, { from, to: to === 'all' ? 'everyone' : to, text, toOwner: to === YOU });
  if (to === YOU) {
    // Only the lead walks to the owner's door; a helper's ask raises its session's hand.
    const lead = leadOf(room, e.who);
    if (!lead) return [];
    lead.askedAt = now;
    // the count of open questions is loom's: the snapshot is read again, never counted here
    return [{ kind: 'ask', from: lead.handle, text }, { kind: 'reload' }];
  }
  if (!fromOwner && !drawn(room, e.who)) return [];
  if (to === 'all' || to?.startsWith('repo:') || to?.startsWith('work:')) return fromOwner ? [] : [{ kind: 'broadcast', from, text }];
  if (!to || !drawn(room, to)) return fromOwner ? [] : [{ kind: 'envelope', from, to: null }];
  // the owner's message may answer a question: the snapshot says whether the hand stays up
  if (fromOwner) return [{ kind: 'envelope', from: YOU, to, owner: true }, { kind: 'reload' }];
  const asks = e.msg_kind === 'request' || e.msg_kind === 'handoff';
  if (asks && mateOf(room, from)) return [{ kind: 'talk', from, to, text }];
  return [{ kind: 'say', from, to, text }];
}

/** One room event: updates the room and says what to act out. `now` is the reader's clock in ms. */
export function applyEvent(room: Room, e: RoomEvent, now: number): Cue[] {
  switch (e.kind) {
    case 'msg.sent':
      return message(room, e, now);
    case 'run.started': {
      const lead = leadOf(room, e.who);
      if (!lead || !e.who || e.who === lead.handle || lead.helpers.some((h) => h.handle === e.who)) return [];
      const seat = freeSeat(lead);
      const name = e.who.slice(lead.handle.length + 1);
      tick(room, { from: e.who, text: 'walked in' });
      if (seat < 0) return [{ kind: 'reload' }];
      lead.helpers.push({ handle: e.who, name, kind: kindOf(name), status: 'busy', seat });
      return [{ kind: 'arrive', helper: e.who }, { kind: 'reload' }];
    }
    case 'run.ended':
    case 'run.lost': {
      const at = helperIn(room, e.who);
      if (!at) return [];
      at.lead.helpers = at.lead.helpers.filter((h) => h !== at.helper);
      tick(room, { from: at.helper.handle, text: `finished${at.helper.item ? ` ${at.helper.item}` : ''} and waved goodbye` });
      return [{ kind: 'leave', helper: at.helper.handle }];
    }
    case 'session.started':
    case 'session.ended':
    case 'session.named':
    case 'needs_you':
      return [{ kind: 'reload' }];
    case 'room.desk_placed':
    case 'room.desk_pinned':
      return e.who && e.desk ? moveDesk(room, e.who, e.desk, e.swapped) : [];
    case 'room.desk_unpinned': {
      // a lapsed pin of a session not in the room frees its lot
      if (e.why === 'lapsed') room.held = room.held.filter((d) => d.handle !== e.who);
      const m = mateOf(room, e.who);
      if (m) m.desk = { ...m.desk, pinned: false };
      return [];
    }
    default:
      return [];
  }
}

/** A feed page: its events in order, then each session's turn state. Events at or before the room's seq are
 *  already in it (a snapshot or an earlier page) and are skipped. */
export function applyFeed(room: Room, feed: Feed, now: number): Cue[] {
  if (feed.reset) return [{ kind: 'reload' }];
  const cues: Cue[] = [];
  for (const e of feed.events) if (e.seq > room.seq) cues.push(...applyEvent(room, e, now));
  for (const p of feed.presence) {
    const h = helperIn(room, p.handle)?.helper;
    if (h) {
      if (h.status !== p.status) cues.push({ kind: 'status', who: h.handle });
      h.status = p.status;
      continue;
    }
    const m = mateOf(room, p.handle);
    if (!m || (m.status === p.status && m.since === p.since)) continue;
    const changed = m.status !== p.status;
    m.status = p.status;
    m.since = p.since;
    if (changed) cues.push({ kind: 'status', who: m.handle });
  }
  room.seq = Math.max(room.seq, feed.next_seq);
  return cues;
}

/** A roommate goes to the owner's door while it waits on the owner with nothing to do, or just after it asked. */
export function wantsDoor(m: Mate, now: number): boolean {
  return (m.status === 'idle' && m.needsYou > 0) || now - m.askedAt < ASK_HOLD_MS;
}

/** When the room's look next changes by the clock alone: an ask's wave and its wait at the door end, or an idle
 *  roommate dozes off. Infinity when nothing is due. */
export function nextWallChange(room: Room, now: number): number {
  let next = Infinity;
  const at = (t: number) => {
    if (t > now && t < next) next = t;
  };
  for (const m of room.mates) {
    at(m.askedAt + WAVE_MS);
    at(m.askedAt + ASK_HOLD_MS);
    if (m.status === 'idle') at(ms(m.since) + RESTING_MS);
  }
  return next;
}

export type DeskPose = 'type' | 'lean' | 'sleep';

/** Busy types, idle leans back, long idle or quiet dozes. */
export function poseOf(status: string, since: string | undefined, now: number): DeskPose {
  if (status === 'busy') return 'type';
  if (status === 'quiet') return 'sleep';
  const at = ms(since);
  return status === 'idle' && Number.isFinite(at) && now - at >= RESTING_MS ? 'sleep' : 'lean';
}

/** A helper with nothing running drifts to the coffee corner. */
export const wantsCoffee = (h: Helper) => h.status !== 'busy';

/** The count on the owner's wall board. */
export const needsYouTotal = (room: Room) => room.mates.reduce((n, m) => n + m.needsYou, 0);

/** The tie between two sessions, 0 to 1. */
export function tieOf(room: Room): (a: string, b: string) => number {
  const w = new Map<string, number>();
  for (const p of room.pairs) w.set(p.a < p.b ? `${p.a}|${p.b}` : `${p.b}|${p.a}`, p.w);
  return (a, b) => w.get(a < b ? `${a}|${b}` : `${b}|${a}`) ?? 0;
}
