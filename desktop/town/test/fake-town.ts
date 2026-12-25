// A stand-in for loom's town feed behind the app's `room` handler, answering as the core does: `town.snapshot`
// from a fixed town, `town.next` at once with the ops past the cursor's tick (empty when nothing changed), and
// `town.pin` as loom would, with the move arriving on the feed. A pushed change wakes the page, as the app does when
// loom's change counter moves. Office calls go to the office's fake.
import type { BridgeReply } from '../src/transport';
import type { Snapshot } from '../src/types';
import { fixtureLaws, fixtureNeeds, fixturePlaque } from '../src/town/fixture';
import type { HallLaw, NeedsYou } from '../src/town/transport';
import type { LetterView, PlaqueDetail, RoutePlan, TownCursor, TownDelta, TownOp, TownSnapshot } from '../src/town/types';
import { answer as officeAnswer } from './fake-bridge';

interface Call {
  id: number;
  op: string;
  args: Record<string, unknown>;
}

export interface FakeTown {
  /** A change in loom: its ops wait for the next `town.next`, and the page is woken. */
  push(ops: TownOp[]): void;
  /** Queues ops without waking the page, as a change the app missed. */
  queue(ops: TownOp[]): void;
  /** The settings the page last asked the app to keep. */
  prefs?: Record<string, unknown>;
  /** Calls the page made, by op. */
  calls: Record<string, number>;
  /** The last arguments of each op. */
  args: Record<string, Record<string, unknown>>;
  /** The town hall's laws, as `town.laws` answers them. */
  laws: HallLaw[];
  /** Needs you, as `needs_you.get` answers it. */
  needs: NeedsYou;
}

export function installFakeTown(win: Window, town: TownSnapshot, office: Snapshot, opts: { oldLoom?: boolean } = {}): FakeTown {
  const w = win as unknown as { webkit: unknown; bridgeCalls: number; loomRoom?: { reply(r: BridgeReply): void; wake(): void }; fakeTown?: FakeTown };
  let tick = town.cursor.tick;
  // every change, by the tick it made, so a page that dropped a delta (hidden) gets it again from its cursor
  const log: { tick: number; ops: TownOp[] }[] = [];
  const calls: Record<string, number> = {};
  const args: Record<string, Record<string, unknown>> = {};
  const letters: LetterView[] = [];
  const reply = (r: BridgeReply) => w.loomRoom?.reply(r);
  const cursor = (): TownCursor => ({ ...town.cursor, seq: town.cursor.seq + tick, tick });
  const delta = (since: number): TownDelta => ({ cursor: cursor(), ops: log.filter((d) => d.tick > since).flatMap((d) => d.ops) });
  const fake: FakeTown = {
    calls,
    args,
    laws: fixtureLaws(),
    needs: fixtureNeeds(),
    queue(ops) {
      log.push({ tick: ++tick, ops });
    },
    push(ops) {
      fake.queue(ops);
      w.loomRoom?.wake();
    },
  };
  const handle = (call: Call) => {
    calls[call.op] = (calls[call.op] ?? 0) + 1;
    args[call.op] = call.args;
    if (call.op === 'room.open') return;
    if (opts.oldLoom) return reply({ id: call.id, ok: false, error: `unknown desktop operation: ${call.op}` });
    try {
      switch (call.op) {
        case 'town.snapshot':
          return reply({ id: call.id, ok: true, value: structuredClone({ ...town, cursor: cursor() }) });
        // the core never parks a call: the ops since the cursor's tick, or none
        case 'town.next':
          return reply({ id: call.id, ok: true, value: delta((call.args.cursor as TownCursor).tick) });
        case 'town.hold':
          return reply({ id: call.id, ok: true, value: 'held' });
        case 'town.pin':
          return reply({ id: call.id, ok: true, value: pin(call.args) });
        // the app keeps the owner's settings in its preferences
        case 'town.prefs.set':
          fake.prefs = { ...call.args };
          return reply({ id: call.id, ok: true, value: { kept: true } });
        case 'town.route':
          return reply({ id: call.id, ok: true, value: route(String(call.args.to)) });
        case 'town.say': {
          const id = `M-${900 + letters.length}`;
          const l: LetterView = { id, to: String(call.args.to), from: 'owner', state: 'queued', at: new Date().toISOString(), via: 'at its next tool call', text: String(call.args.text).slice(0, 80) };
          letters.push(l);
          fake.push([{ op: 'mail', m: l }]);
          return reply({ id: call.id, ok: true, value: { sent: { id, to: l.to, recipients: [l.to] }, plan: route(l.to) } });
        }
        case 'town.receipts':
          return reply({ id: call.id, ok: true, value: letters.filter((l) => l.id === call.args.letter) });
        case 'town.plaque':
          return reply({ id: call.id, ok: true, value: plaque(String(call.args.resident)) });
        case 'town.laws':
          return reply({ id: call.id, ok: true, value: structuredClone(fake.laws) });
        case 'town.law.revoke':
        case 'town.law.make': {
          const law = fake.laws.find((l) => l.id === call.args.law || l.kind === call.args.kind);
          if (!law) throw new Error('no such law');
          if (call.op === 'town.law.revoke') law.revoked_at = new Date().toISOString();
          else delete law.revoked_at;
          return reply({ id: call.id, ok: true, value: structuredClone(law) });
        }
        case 'needs_you.get':
          return reply({ id: call.id, ok: true, value: structuredClone(fake.needs) });
        // an answer closes the row, and loom's count goes down with it; like loom, only a plain ask with its own button
        case 'town.answer': {
          const row = fake.needs.rows.find((r) => r.id === call.args.id);
          if (!row) throw new Error(`no open ask ${String(call.args.id)}`);
          if (row.plan || row.state !== 'ready' || !row.actions.some((a) => a.op === 'decision.answer' && !a.touch_id && a.args.answer === call.args.answer)) throw new Error(`${row.id}: open it on Today`);
          fake.needs.rows = fake.needs.rows.filter((r) => r !== row);
          fake.needs.count = fake.needs.rows.length;
          fake.push([{ op: 'sum', s: { need_you: fake.needs.count } }]);
          return reply({ id: call.id, ok: true, value: { id: row.id, answer: call.args.answer } });
        }
        case 'town.yard':
          return reply({ id: call.id, ok: true, value: structuredClone(town.yard) });
        case 'town.clear':
          return reply({ id: call.id, ok: true, value: { shown: true } });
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
  const route = (to: string): RoutePlan => {
    const r = town.residents.find((x) => x.id === to);
    return { to, path: ['queued', 'offered', 'confirmed'], wakes: [], turns: r?.kind === 'helper' ? 0 : 1, note: r?.runtime === 'codex' ? 'at its next prompt' : 'at its next tool call' };
  };
  const plaque = (id: string): PlaqueDetail => {
    const p = fixturePlaque(id);
    if (!p) throw new Error(`no plaque for ${id}`);
    return p;
  };
  // a pin moves the home, swapping with the home already on that lot
  const pin = (args: Record<string, unknown>) => {
    const r = town.residents.find((x) => x.id === args.resident && x.kind === 'session');
    const d = town.districts.find((x) => x.id === args.district);
    if (!r?.lot || !d) throw new Error(`no home for ${String(args.resident)}`);
    const x = Number(args.x),
      z = Number(args.z);
    // loom's own lots, centred on the district as it places them; the page draws its own
    const lots = Array.from({ length: d.lots }, (_, i) => ({ x: d.x + (i - (d.lots - 1) / 2) * 10.5, z: d.z }));
    if (!lots.some((l) => Math.hypot(l.x - x, l.z - z) < 1)) throw new Error('not a lot of that district');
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
