// A stand-in for the app's `room` message handler: it answers the office's calls from a fixture snapshot and acts
// on desk writes as loom does, so a test page runs the office's real bridge transport without the app.
import type { BridgeReply } from '../src/transport';
import type { Desk, Feed, Pinned, RoomEvent, Snapshot } from '../src/types';

const SAME_SPOT = 1.5;

interface Call {
  id: number;
  op: string;
  args: Record<string, unknown>;
}

/** Answers a call as the app would; throws loom's error message for a refused one. `feed` holds the events pushed
 *  since the snapshot. */
export function answer(snap: Snapshot, { op, args }: Call, feed: RoomEvent[] = []): unknown {
  const sessionOf = (h: unknown) => snap.members.find((m) => m.handle === h && !m.parent);
  switch (op) {
    case 'room.snapshot':
      return snap;
    case 'room.events':
      return { events: feed.filter((e) => e.seq > Number(args.since_seq)), next_seq: Math.max(snap.seq, Number(args.since_seq)), presence: [] } satisfies Feed;
    case 'room.desk.pin': {
      const me = sessionOf(args.session);
      if (!me?.desk) throw new Error(`no desk for ${String(args.session)}`);
      const x = Number(args.x),
        z = Number(args.z);
      const old = me.desk;
      const other = snap.members.find((m) => m !== me && !m.parent && m.desk && Math.hypot(m.desk.x - x, m.desk.z - z) < SAME_SPOT);
      me.desk = { x, z, pinned: true };
      if (!other?.desk) return { handle: me.handle, desk: me.desk } satisfies Pinned;
      other.desk = { x: old.x, z: old.z, pinned: other.desk.pinned };
      return { handle: me.handle, desk: me.desk, swapped: { handle: other.handle, desk: other.desk } } satisfies Pinned;
    }
    case 'room.desk.unpin': {
      const me = sessionOf(args.session);
      if (!me?.desk) throw new Error(`no desk for ${String(args.session)}`);
      me.desk = { ...me.desk, pinned: false };
      return me.desk satisfies Desk;
    }
    case 'room.desk.hold':
      return new Date(Date.now() + Number(args.secs) * 1000).toISOString();
    case 'room.open':
      return undefined;
    default:
      throw new Error(`the office can't ask for ${op}`);
  }
}

/** What a test page drives the fake with: an event loom recorded, then the app's wake. */
export interface FakeRoom {
  push(event: Omit<RoomEvent, 'seq' | 'at'>): void;
  /** The app's wake alone, with nothing new in the feed. */
  wake(): void;
}

/** Installs the fake handler on `win`; replies arrive a task later, as the app's do. `oldLoom` answers as a loom
 *  without the room map does. Every call is counted in `win.bridgeCalls` and logged with its time in
 *  `win.bridgeLog`; `win.fakeRoom` pushes events and wakes the page as the app does. */
export function installFakeBridge(win: Window, snap: Snapshot, oldLoom = false) {
  const w = win as unknown as {
    webkit: unknown;
    bridgeCalls: number;
    bridgeLog: { op: string; at: number }[];
    fakeRoom: FakeRoom;
    loomRoom?: { reply(r: BridgeReply): void; wake(): void };
  };
  const feed: RoomEvent[] = [];
  w.bridgeCalls = 0;
  w.bridgeLog = [];
  w.fakeRoom = {
    push(event) {
      snap.seq++;
      feed.push({ ...event, seq: snap.seq, at: new Date().toISOString() });
      w.loomRoom?.wake();
    },
    wake: () => w.loomRoom?.wake(),
  };
  w.webkit = {
    messageHandlers: {
      room: {
        postMessage(call: Call) {
          w.bridgeCalls++;
          w.bridgeLog.push({ op: call.op, at: performance.now() });
          setTimeout(() => {
            if (call.op === 'room.open') return;
            let reply: BridgeReply;
            try {
              if (oldLoom) throw new Error(`unknown desktop operation: ${call.op}`);
              reply = { id: call.id, ok: true, value: structuredClone(answer(snap, call, feed)) };
            } catch (e) {
              reply = { id: call.id, ok: false, error: e instanceof Error ? e.message : String(e) };
            }
            w.loomRoom?.reply(reply);
          });
        },
      },
    },
  };
}
