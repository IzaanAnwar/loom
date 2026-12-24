// A stand-in for loom's town feed behind the app's `room` handler: `town.snapshot` from a fixed town, `town.next`
// parked until the test pushes a delta (or a heartbeat), and `town.pin` answered as loom would, with the move
// arriving on the feed. Office calls go to the office's fake.
import type { BridgeReply } from '../src/transport';
import type { Snapshot } from '../src/types';
import { lotsOf } from '../src/town/layout';
import type { TownCursor, TownDelta, TownOp, TownSnapshot } from '../src/town/types';
import { answer as officeAnswer } from './fake-bridge';

const HEARTBEAT_MS = 25_000;

interface Call {
  id: number;
  op: string;
  args: Record<string, unknown>;
}

export interface FakeTown {
  /** Queues ops for the next `town.next`, as loom would after a change. */
  push(ops: TownOp[]): void;
  /** The settings the page last asked the app to keep. */
  prefs?: Record<string, unknown>;
  /** Calls the page made, by op. */
  calls: Record<string, number>;
}

export function installFakeTown(win: Window, town: TownSnapshot, office: Snapshot, opts: { oldLoom?: boolean } = {}): FakeTown {
  const w = win as unknown as { webkit: unknown; bridgeCalls: number; loomRoom?: { reply(r: BridgeReply): void }; fakeTown?: FakeTown };
  let seq = town.cursor.seq;
  let queued: TownOp[] = [];
  // every delta given out, so a page that dropped one (hidden) gets it again from its cursor
  const log: { seq: number; ops: TownOp[] }[] = [];
  let parked: { call: Call; timer: number } | null = null;
  const calls: Record<string, number> = {};
  const reply = (r: BridgeReply) => w.loomRoom?.reply(r);
  const delta = (since = seq): TownDelta => {
    if (queued.length) log.push({ seq: ++seq, ops: queued });
    queued = [];
    return { cursor: { ...town.cursor, seq }, ops: log.filter((d) => d.seq > since).flatMap((d) => d.ops) };
  };
  const flush = () => {
    if (!parked || !queued.length) return;
    const p = parked;
    parked = null;
    clearTimeout(p.timer);
    reply({ id: p.call.id, ok: true, value: delta((p.call.args.cursor as TownCursor).seq) });
  };
  const fake: FakeTown = {
    calls,
    push(ops) {
      queued.push(...ops);
      flush();
    },
  };
  const handle = (call: Call) => {
    calls[call.op] = (calls[call.op] ?? 0) + 1;
    if (call.op === 'room.open') return;
    if (opts.oldLoom) return reply({ id: call.id, ok: false, error: `unknown desktop operation: ${call.op}` });
    try {
      switch (call.op) {
        case 'town.snapshot':
          return reply({ id: call.id, ok: true, value: structuredClone({ ...town, cursor: { ...town.cursor, seq } }) });
        case 'town.next': {
          const at = (call.args.cursor as TownCursor).seq;
          if (queued.length || at < seq) return reply({ id: call.id, ok: true, value: delta(at) });
          // one call in flight: a second parks in place of the first, which answers empty
          if (parked) {
            clearTimeout(parked.timer);
            reply({ id: parked.call.id, ok: true, value: { cursor: { ...town.cursor, seq }, ops: [] } });
          }
          const timer = window.setTimeout(() => {
            parked = null;
            reply({ id: call.id, ok: true, value: delta(at) });
          }, HEARTBEAT_MS);
          parked = { call, timer };
          return;
        }
        case 'town.pin':
          return reply({ id: call.id, ok: true, value: pin(call.args) });
        // the app keeps the owner's settings in its preferences
        case 'town.prefs.set':
          fake.prefs = { ...call.args };
          return reply({ id: call.id, ok: true, value: { kept: true } });
        case 'town.unpin': {
          const r = town.residents.find((x) => x.id === call.args.resident);
          if (!r?.lot) throw new Error(`no home for ${String(call.args.resident)}`);
          r.lot = { ...r.lot, pinned: false };
          fake.push([{ op: 'lot', id: r.id, district: r.district, x: r.lot.x, z: r.lot.z, pinned: false }]);
          return reply({ id: call.id, ok: true, value: { resident: r.id, lot: r.lot } });
        }
        default:
          return reply({ id: call.id, ok: true, value: structuredClone(officeAnswer(office, call)) });
      }
    } catch (e) {
      reply({ id: call.id, ok: false, error: e instanceof Error ? e.message : String(e) });
    }
  };
  // a pin moves the home, swapping with the home already on that lot
  const pin = (args: Record<string, unknown>) => {
    const r = town.residents.find((x) => x.id === args.resident && x.kind === 'session');
    const d = town.districts.find((x) => x.id === args.district);
    if (!r?.lot || !d) throw new Error(`no home for ${String(args.resident)}`);
    const x = Number(args.x),
      z = Number(args.z);
    if (!lotsOf(d).some((l) => Math.hypot(l.x - x, l.z - z) < 1)) throw new Error('not a lot of that district');
    const other = town.residents.find((o) => o !== r && o.kind === 'session' && o.district === d.id && o.lot && Math.hypot(o.lot.x - x, o.lot.z - z) < 1);
    const old = r.lot;
    r.lot = { x, z, pinned: true };
    r.district = d.id;
    const ops: TownOp[] = [{ op: 'lot', id: r.id, district: d.id, x, z, pinned: true }];
    if (other?.lot) {
      other.lot = { x: old.x, z: old.z, pinned: other.lot.pinned };
      ops.push({ op: 'lot', id: other.id, district: d.id, x: old.x, z: old.z, pinned: other.lot.pinned });
    }
    fake.push(ops);
    return { resident: r.id, lot: r.lot, swapped: other ? { resident: other.id, lot: other.lot } : undefined };
  };
  w.bridgeCalls = 0;
  w.fakeTown = fake;
  w.webkit = {
    messageHandlers: {
      room: {
        postMessage(call: Call) {
          w.bridgeCalls++;
          setTimeout(() => handle(call));
        },
      },
    },
  };
  return fake;
}
