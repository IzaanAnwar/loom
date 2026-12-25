// Where the office reads the room from: the app's bridge to loom's core. The app answers with loom's own shapes
// (`types.ts`); a test page puts a fake bridge in its place.
import type { Desk, Feed, Pinned, Snapshot } from './types';

export interface RoomTransport {
  snapshot(): Promise<Snapshot>;
  events(sinceSeq: number, limit?: number): Promise<Feed>;
  /** The owner drops a roommate at (x, z): its desk is pinned there, swapping with a desk already there. */
  pin(session: string, x: number, z: number): Promise<Pinned>;
  /** "Let loom place it". */
  unpin(session: string): Promise<Desk>;
  /** Loom moves no desk for `secs` (at most 600): a drag is live. */
  hold(secs: number): Promise<string>;
  /** Calls `wake` when the room may have changed, so the office reads the feed at once. Returns the unsubscribe. */
  subscribe(wake: () => void): () => void;
}

const HOLD_MAX_SECS = 600;
const holdSecs = (secs: number) => Math.max(1, Math.min(HOLD_MAX_SECS, Math.round(secs)));

/** A reply from the Mac app's bridge: the operation's result, or loom's error message. */
export const NEEDS_ROOM_MAP = "Office needs loom's room map. Update loom to see the office.";

/** A failed call's words for the owner: an app whose loom predates the room map has none of the office's
 *  operations, which is an update to make, not an error. */
export function explain(e: unknown): string {
  const text = e instanceof Error ? e.message : String(e);
  return /unknown desktop operation/i.test(text) ? NEEDS_ROOM_MAP : text;
}

export interface BridgeReply {
  id: number;
  ok: boolean;
  value?: unknown;
  error?: string;
}

interface BridgeWindow {
  webkit?: { messageHandlers?: { room?: { postMessage(m: unknown): void } } };
  loomRoom?: { reply(r: BridgeReply): void; wake(): void };
}

/** The Mac app: each call is a message to the app's `room` handler, which calls loom's FFI and answers through
 *  `window.loomRoom.reply`; the app calls `window.loomRoom.wake()` when the store changed. */
export type BridgeCall = <T>(op: string, args: Record<string, unknown>) => Promise<T>;

export function bridgeTransport(win: Window = window): RoomTransport & { open(session: string): void; escape(): void; picked(facts: unknown): void; call: BridgeCall } {
  const w = win as unknown as BridgeWindow;
  const handler = w.webkit?.messageHandlers?.room;
  if (!handler) throw new Error('the room bridge is not available');
  const waiting = new Map<number, { resolve(v: unknown): void; reject(e: Error): void }>();
  const wakers = new Set<() => void>();
  let next = 1;
  w.loomRoom = {
    reply(r) {
      const call = waiting.get(r.id);
      if (!call) return;
      waiting.delete(r.id);
      if (r.ok) call.resolve(r.value);
      else call.reject(new Error(r.error ?? 'the app refused the call'));
    },
    wake() {
      for (const f of wakers) f();
    },
  };
  const call = <T>(op: string, args: Record<string, unknown>) =>
    new Promise<T>((resolve, reject) => {
      const id = next++;
      waiting.set(id, { resolve: (v) => resolve(v as T), reject });
      handler.postMessage({ id, op, args });
    });
  return {
    call,
    snapshot: () => call<Snapshot>('room.snapshot', {}),
    events: (since, limit) => call<Feed>('room.events', limit === undefined ? { since_seq: since } : { since_seq: since, limit }),
    pin: (session, x, z) => call<Pinned>('room.desk.pin', { session, x, z }),
    unpin: (session) => call<Desk>('room.desk.unpin', { session }),
    hold: (secs) => call<string>('room.desk.hold', { secs: holdSecs(secs) }),
    subscribe(wake) {
      wakers.add(wake);
      return () => wakers.delete(wake);
    },
    // the app shows the session's conversation; it sends no answer
    open: (session) => handler.postMessage({ id: 0, op: 'room.open', args: { session } }),
    // an Esc the page had nothing to close for: the app closes its own panel; no answer
    escape: () => handler.postMessage({ id: 0, op: 'town.escape', args: {} }),
    // the picked resident's facts for the dock's head; none when nothing is picked; no answer
    picked: (facts) => handler.postMessage({ id: 0, op: 'town.picked', args: facts ?? {} }),
  };
}
