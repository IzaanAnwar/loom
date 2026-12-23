// The town's feed over the app's bridge: one `town.next` call in flight at a time, asked again only once the last
// delta is applied, so a slow page gets fewer, larger deltas instead of a queue (credit pull).
import type { BridgeCall } from '../transport';
import type { TownCursor, TownDelta, TownSnapshot } from './types';

export const NEEDS_TOWN = "Town needs loom's town feed. Update loom to see the town.";

export interface TownTransport {
  snapshot(): Promise<TownSnapshot>;
  /** Answers when loom has ops past `cursor`, or empty after a while as a heartbeat. */
  next(cursor: TownCursor): Promise<TownDelta>;
  /** The owner drops a session's home on a lot: loom pins it there (and may swap). */
  pin(resident: string, district: string, x: number, z: number): Promise<unknown>;
  unpin(resident: string): Promise<unknown>;
  /** Loom moves no home for `secs` (at most 600): a drag is live. */
  hold(secs: number): Promise<unknown>;
  /** The app shows the resident's conversation. */
  open(resident: string): void;
}

export function townTransport(call: BridgeCall, open: (resident: string) => void): TownTransport {
  return {
    snapshot: () => call<TownSnapshot>('town.snapshot', {}),
    next: (cursor) => call<TownDelta>('town.next', { cursor }),
    pin: (resident, district, x, z) => call('town.pin', { resident, district, x, z }),
    unpin: (resident) => call('town.unpin', { resident }),
    hold: (secs) => call('room.desk.hold', { secs: Math.max(1, Math.min(600, Math.round(secs))) }),
    open,
  };
}

/** A failed call in the owner's words: a loom without the town's operations is an update to make. */
export function explainTown(e: unknown): string {
  const text = e instanceof Error ? e.message : String(e);
  return /unknown desktop operation/i.test(text) ? NEEDS_TOWN : text;
}

/** Pulls deltas one at a time while `running()` holds, applying each before asking again. */
export async function pull(t: TownTransport, cursor: () => TownCursor, apply: (d: TownDelta) => void, running: () => boolean, failed: (e: unknown) => void) {
  while (running()) {
    let d: TownDelta;
    try {
      d = await t.next(cursor());
    } catch (e) {
      failed(e);
      return;
    }
    if (!running()) return;
    apply(d);
  }
}
