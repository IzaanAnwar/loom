// The town as loom last told it: residents, districts, roadblocks and the headline numbers, updated op by op
// from `town.next`. Pure data, no three.js; the scene is computed from it (`spec.ts`).
import { arrange, lotsIn, type Spot } from './place';
import type { BlockView, Cue, DistrictView, HallView, LetterView, Lot, Patch, PlaqueView, PlotView, ResidentView, Summary, TownCursor, TownDelta, TownSnapshot } from './types';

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
  summary: Summary;
  readonly residents = new Map<string, ResidentView>();
  readonly districts = new Map<string, DistrictView>();
  readonly blocks = new Map<string, BlockView>();
  readonly plaques = new Map<string, PlaqueView>();
  readonly letters = new Map<string, LetterView>();
  readonly yard = new Map<string, PlotView>();
  hall: HallView;
  /** Bumped on every change, so views can tell a new town from the last one they drew. */
  version = 0;
  /** Where loom put each district and home; the maps above hold where the town draws them (`place.ts`). */
  private readonly coreDistricts = new Map<string, DistrictView>();
  private readonly coreLots = new Map<string, Lot>();

  constructor(snap: TownSnapshot) {
    this.cursor = snap.cursor;
    this.summary = snap.summary;
    this.hall = snap.hall;
    this.load(snap);
  }

  private load(snap: TownSnapshot) {
    this.cursor = snap.cursor;
    this.summary = { ...snap.summary };
    this.hall = snap.hall;
    for (const m of [this.residents, this.districts, this.blocks, this.plaques, this.letters, this.yard]) m.clear();
    for (const d of snap.districts) this.districts.set(d.id, { ...d });
    for (const r of snap.residents) this.residents.set(r.id, { ...r });
    for (const b of snap.blocks) this.blocks.set(b.id, { ...b });
    for (const p of snap.plaques) this.plaques.set(p.id, { ...p });
    for (const l of snap.letters) this.letters.set(l.id, { ...l });
    for (const p of snap.yard) this.yard.set(p.id, { ...p });
    this.coreDistricts.clear();
    this.coreLots.clear();
    for (const d of snap.districts) this.coreDistricts.set(d.id, { ...d });
    for (const r of snap.residents) if (r.lot) this.coreLots.set(r.id, { ...r.lot });
    this.arrange();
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
          if (op.r.lot) this.coreLots.set(op.r.id, { ...op.r.lot });
          else this.coreLots.delete(op.r.id);
          changed = true;
          break;
        case 'res~': {
          const r = this.residents.get(op.id);
          if (r) patch(r, op.f);
          if (r && 'lot' in op.f) {
            if (op.f.lot) this.coreLots.set(op.id, { ...op.f.lot });
            else this.coreLots.delete(op.id);
          }
          changed ||= !!r;
          break;
        }
        case 'res-':
          this.coreLots.delete(op.id);
          changed = this.residents.delete(op.id) || changed;
          break;
        case 'lot': {
          const r = this.residents.get(op.id);
          if (r) {
            r.district = op.district;
            // no lot now: the home is gone from the street, never put at the origin
            if (op.x === null || op.z === null) this.coreLots.delete(op.id);
            else this.coreLots.set(op.id, { x: op.x, z: op.z, pinned: op.pinned });
            changed = true;
          }
          break;
        }
        case 'dist':
          this.districts.set(op.d.id, { ...op.d });
          this.coreDistricts.set(op.d.id, { ...op.d });
          changed = true;
          break;
        case 'dist-':
          changed = this.dropDistrict(op.id) || changed;
          break;
        case 'blk+':
          this.blocks.set(op.b.id, { ...op.b });
          changed = true;
          break;
        case 'blk~': {
          const b = this.blocks.get(op.id);
          if (b) patch(b, op.f);
          changed ||= !!b;
          break;
        }
        case 'blk-':
          changed = this.blocks.delete(op.id) || changed;
          break;
        case 'sum':
          patch(this.summary, op.s);
          changed = true;
          break;
        case 'plaque':
          this.plaques.set(op.p.id, { ...op.p });
          changed = true;
          break;
        case 'plaque-':
          changed = this.plaques.delete(op.id) || changed;
          break;
        // letters, the hall and the yard are kept as loom sends them; the town draws none of them yet
        case 'mail':
          this.letters.set(op.m.id, { ...op.m });
          break;
        case 'mail-':
          this.letters.delete(op.id);
          break;
        case 'hall':
          this.hall = op.h;
          break;
        case 'yard':
          this.yard.set(op.p.id, { ...op.p });
          break;
        case 'yard-':
          this.yard.delete(op.id);
          break;
        case 'cue':
          cues.push(op.c);
          break;
      }
    }
    this.cursor = delta.cursor;
    if (changed) {
      this.arrange();
      this.version++;
    }
    return { changed, cues, resynced: false };
  }

  /** A repo left the town: its district goes, and anyone loom left in it (a street with no district draws nowhere). */
  private dropDistrict(id: string): boolean {
    this.coreDistricts.delete(id);
    if (!this.districts.delete(id)) return false;
    for (const [rid, r] of this.residents) if (r.district === id) this.residents.delete(rid);
    return true;
  }

  /** Packs the streets (`place.ts`): each district gets its spot and one lot per home, the homes in loom's
   *  west-to-east order. */
  /** Where each street stood last time, so it keeps its place. */
  private spots = new Map<string, Spot>();

  private arrange() {
    const homes = new Map<string, ResidentView[]>();
    for (const r of this.residents.values()) {
      const lot = this.coreLots.get(r.id);
      if (r.kind !== 'session' || !lot) {
        if (r.kind === 'session') delete r.lot;
        continue;
      }
      const list = homes.get(r.district) ?? [];
      list.push(r);
      homes.set(r.district, list);
    }
    const spots = arrange([...this.coreDistricts.values()].filter((d) => this.districts.has(d.id)), (id) => homes.get(id)?.length ?? 0, this.spots);
    this.spots = spots;
    for (const d of this.districts.values()) {
      const spot = spots.get(d.id);
      if (!spot) continue;
      Object.assign(d, { x: spot.x, z: spot.z, lots: spot.lots });
      const list = (homes.get(d.id) ?? []).sort((a, b) => this.coreLots.get(a.id)!.x - this.coreLots.get(b.id)!.x || a.id.localeCompare(b.id));
      lotsIn(d).forEach((l, i) => (list[i].lot = { ...l, pinned: this.coreLots.get(list[i].id)!.pinned }));
    }
    // a home whose district loom has not sent has no street to stand on
    for (const r of this.residents.values()) if (r.kind === 'session' && !this.districts.has(r.district)) delete r.lot;
  }

  /** Where loom keeps a lot of district `id` that the town draws at `slot` (west to east): the spot of the home
   *  drawn there, or one lot past the last. For a pin, which loom snaps to its own lots. */
  coreLotAt(id: string, slot: number): { x: number; z: number } | null {
    const core = this.coreDistricts.get(id);
    if (!core) return null;
    const homes = this.homesIn(id);
    const at = homes[slot] && this.coreLots.get(homes[slot].id);
    if (at) return { x: at.x, z: at.z };
    const last = homes.length ? this.coreLots.get(homes[homes.length - 1].id) : undefined;
    return last ? { x: last.x + 10.5, z: last.z } : { x: core.x, z: core.z };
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

/** Merges a core patch field by field: null takes the field away (a dropped action, a lowered hand). */
function patch<T extends object>(into: T, f: Patch<T>) {
  const id = (into as { id?: unknown }).id;
  for (const [k, v] of Object.entries(f)) {
    if (v === null) delete (into as Record<string, unknown>)[k];
    else (into as Record<string, unknown>)[k] = v;
  }
  if (id !== undefined) (into as { id?: unknown }).id = id;
}
