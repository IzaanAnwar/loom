// The town's feed over the app's bridge. `town.next` answers at once, empty when nothing changed; the page asks
// only when the app wakes it (pacer.ts), so a slow page gets fewer, larger deltas instead of a queue.
import type { BridgeCall } from '../transport';
import type { TownCursor, TownDelta, TownSnapshot } from './types';

/** What the town says on a loom whose core has no town feed yet: news, not an error. */
export const NEEDS_TOWN = 'The town arrives with the next loom update.';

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
}

export function townTransport(call: BridgeCall, open: (resident: string) => void, subscribe: (wake: () => void) => () => void): TownTransport {
  return {
    snapshot: () => call<TownSnapshot>('town.snapshot', {}),
    next: (cursor) => call<TownDelta>('town.next', { cursor }),
    pin: (resident, district, x, z) => call('town.pin', { resident, district, x, z }),
    unpin: (resident) => call('town.unpin', { resident }),
    hold: (secs) => call('town.hold', { secs: Math.max(0, Math.min(600, Math.round(secs))) }),
    open,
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
