// The town's feed over the app's bridge. `town.next` answers at once, empty when nothing changed; the page asks
// only when the app wakes it (pacer.ts), so a slow page gets fewer, larger deltas instead of a queue.
import type { BridgeCall } from '../transport';
import type { Clear, LawView, LetterView, PlaqueDetail, PlotView, RoutePlan, TownCursor, TownDelta, TownSnapshot } from './types';

/** What the town says on a loom whose core has no town feed yet: news, not an error. */
export const NEEDS_TOWN = 'The town arrives with the next loom update.';

/** A letter the owner sent: its message id, and how it travels. */
export interface Said {
  sent: { id: string; to: string; recipients: string[]; note?: string };
  plan: RoutePlan;
}

/** One of Needs you's rows, as `needs_you.get` sends it: what waits on the owner and the buttons that answer it. */
export interface NeedRow {
  id: string;
  kind: 'decision' | 'gate' | 'task' | 'command' | 'look' | 'merge';
  what: string;
  unblocks: string;
  state: 'ready' | 'not_ready' | 'on_hold';
  actions: { label: string; op: string; args: Record<string, unknown>; touch_id?: boolean }[];
  under?: NeedRow[];
  opened_at?: string;
  /** A plan an agent proposed: approved with its items on Today, never at the door. */
  plan?: boolean;
}

/** Needs you: its rows, most blocking first, and the count every surface shows. */
export interface NeedsYou {
  rows: NeedRow[];
  count: number;
}

/** A law at the town hall, with what agents did under it. */
export type HallLaw = LawView & { receipts: { at: string; what: string }[] };

export interface TownTransport {
  snapshot(): Promise<TownSnapshot>;
  /** The ops past `cursor`, at once; empty when nothing changed. */
  next(cursor: TownCursor): Promise<TownDelta>;
  /** Calls `wake` when loom changed (the app's change counter moved). Returns the unsubscribe. */
  subscribe(wake: () => void): () => void;
  /** The owner drops a session's home on a lot: loom pins it there (and may swap). */
  pin(resident: string, district: string, x: number, z: number): Promise<unknown>;
  unpin(resident: string): Promise<unknown>;
  /** Loom moves no home for `secs` (at most 600): a drag is live. */
  hold(secs: number): Promise<unknown>;
  /** The app shows the resident's conversation. */
  open(resident: string): void;
  /** How a letter to `to` would travel and what it costs; a pure read. */
  route(to: string): Promise<RoutePlan>;
  /** The owner's letter to a resident. */
  say(to: string, text: string): Promise<Said>;
  /** A letter's deliveries, one per recipient. */
  receipts(letter: string): Promise<LetterView[]>;
  /** A retired resident's record. */
  plaque(resident: string): Promise<PlaqueDetail>;
  laws(): Promise<HallLaw[]>;
  /** A kind of ask becomes a law (Touch ID every time); `from` the asks it answers. */
  makeLaw(kind: string, from?: string[]): Promise<LawView>;
  revokeLaw(law: string): Promise<LawView>;
  yard(): Promise<PlotView[]>;
  /** What waits on the owner, the same rows and count as the app's Needs you. */
  needsYou(): Promise<NeedsYou>;
  /** The owner answers a plain ask with one of its own buttons; loom refuses anything else. */
  answer(id: string, answer: string): Promise<unknown>;
  /** A roadblock's clear that the app carries out: open an ask, the queue or settings, or one more builder. */
  clear(c: Clear): Promise<unknown>;
}

export function townTransport(call: BridgeCall, open: (resident: string) => void, subscribe: (wake: () => void) => () => void): TownTransport {
  return {
    snapshot: () => call<TownSnapshot>('town.snapshot', {}),
    next: (cursor) => call<TownDelta>('town.next', { cursor }),
    pin: (resident, district, x, z) => call('town.pin', { resident, district, x, z }),
    unpin: (resident) => call('town.unpin', { resident }),
    hold: (secs) => call('town.hold', { secs: Math.max(0, Math.min(600, Math.round(secs))) }),
    open,
    route: (to) => call<RoutePlan>('town.route', { to }),
    say: (to, text) => call<Said>('town.say', { to, text }),
    receipts: (letter) => call<LetterView[]>('town.receipts', { letter }),
    plaque: (resident) => call<PlaqueDetail>('town.plaque', { resident }),
    laws: () => call<HallLaw[]>('town.laws', {}),
    makeLaw: (kind, from) => call<LawView>('town.law.make', from?.length ? { kind, from } : { kind }),
    revokeLaw: (law) => call<LawView>('town.law.revoke', { law }),
    yard: () => call<PlotView[]>('town.yard', {}),
    needsYou: () => call<NeedsYou>('needs_you.get', {}),
    answer: (id, answer) => call('town.answer', { id, answer }),
    clear: (c) => call('town.clear', { op: c.op, args: c.args }),
    subscribe,
  };
}

/** A loom whose core predates the town: the call names an operation it does not know. */
export function beforeTown(e: unknown): boolean {
  return /unknown desktop operation/i.test(e instanceof Error ? e.message : String(e));
}

/** A failed call in the owner's words: a loom without the town's operations is an update to make. */
export function explainTown(e: unknown): string {
  return beforeTown(e) ? NEEDS_TOWN : e instanceof Error ? e.message : String(e);
}
