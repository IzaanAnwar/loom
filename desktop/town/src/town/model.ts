// The town as loom last told it: residents, districts, roadblocks and the headline numbers, updated op by op
// from `town.next`. Pure data, no three.js; the scene is computed from it (`spec.ts`).
import type { BlockView, Cue, DistrictView, PlaqueView, ResidentView, Summary, TownCursor, TownDelta, TownSnapshot } from './types';

export interface Applied {
  /** Something the scene draws changed. */
  changed: boolean;
  /** Motion to act out now; never state. */
  cues: Cue[];
  /** The delta replaced the whole town. */
  resynced: boolean;
}

export class TownModel {
  cursor: TownCursor;
  clock: string;
  summary: Summary;
  readonly residents = new Map<string, ResidentView>();
  readonly districts = new Map<string, DistrictView>();
  readonly blocks = new Map<string, BlockView>();
  readonly plaques = new Map<string, PlaqueView>();
  /** Bumped on every change, so views can tell a new town from the last one they drew. */
  version = 0;

  constructor(snap: TownSnapshot) {
    this.cursor = snap.cursor;
    this.clock = snap.clock;
    this.summary = snap.summary;
    this.load(snap);
  }

  private load(snap: TownSnapshot) {
    this.cursor = snap.cursor;
    this.clock = snap.clock;
    this.summary = { ...snap.summary };
    for (const m of [this.residents, this.districts, this.blocks, this.plaques]) m.clear();
    for (const d of snap.districts) this.districts.set(d.id, { ...d });
    for (const r of snap.residents) this.residents.set(r.id, { ...r });
    for (const b of snap.blocks) this.blocks.set(b.id, { ...b });
    for (const p of snap.plaques) this.plaques.set(p.id, { ...p });
    this.version++;
  }

  /** Applies one delta from `town.next`, in order. An op about something the town does not hold is skipped. */
  apply(delta: TownDelta): Applied {
    if (delta.resync) {
      this.load(delta.resync);
      return { changed: true, cues: [], resynced: true };
    }
    const cues: Cue[] = [];
    let changed = false;
    for (const op of delta.ops) {
      switch (op.op) {
        case 'res+':
          this.residents.set(op.r.id, { ...op.r });
          changed = true;
          break;
        case 'res~': {
          const r = this.residents.get(op.id);
          if (r) Object.assign(r, op.f, { id: r.id });
          changed ||= !!r;
          break;
        }
        case 'res-':
          changed = this.residents.delete(op.id) || changed;
          break;
        case 'lot': {
          const r = this.residents.get(op.id);
          if (r) {
            r.district = op.district;
            r.lot = { x: op.x, z: op.z, pinned: op.pinned };
            changed = true;
          }
          break;
        }
        case 'dist':
          this.districts.set(op.d.id, { ...op.d });
          changed = true;
          break;
        case 'blk+':
          this.blocks.set(op.b.id, { ...op.b });
          changed = true;
          break;
        case 'blk~': {
          const b = this.blocks.get(op.id);
          if (b) Object.assign(b, op.f, { id: b.id });
          changed ||= !!b;
          break;
        }
        case 'blk-':
          changed = this.blocks.delete(op.id) || changed;
          break;
        case 'sum':
          Object.assign(this.summary, op.s);
          changed = true;
          break;
        case 'plaque':
          this.plaques.set(op.p.id, { ...op.p });
          changed = true;
          break;
        case 'cue':
          cues.push(op.c);
          break;
      }
    }
    this.cursor = delta.cursor;
    if (changed) this.version++;
    return { changed, cues, resynced: false };
  }

  /** A session's helpers, by seat. */
  helpersOf(id: string): ResidentView[] {
    return [...this.residents.values()].filter((r) => r.parent === id).sort((a, b) => (a.seat ?? 0) - (b.seat ?? 0));
  }

  /** The sessions of a district, west to east. */
  homesIn(district: string): ResidentView[] {
    return [...this.residents.values()].filter((r) => r.kind === 'session' && r.district === district && r.lot).sort((a, b) => a.lot!.x - b.lot!.x);
  }

  /** A resident by id, or by its given name among the living (names are unique while alive). */
  find(key: string): ResidentView | undefined {
    const byId = this.residents.get(key);
    if (byId) return byId;
    const lower = key.toLowerCase();
    for (const r of this.residents.values()) if (r.name.toLowerCase() === lower) return r;
    return undefined;
  }
}
