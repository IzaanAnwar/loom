// The scene as data: what to draw for each resident, home and roadblock, at which level of detail, from the
// model, the layout and the camera. Tested without a GPU; the renderer only applies it (`stage.ts`).
import { coffeeAt, porchAt, seatAt } from './layout';
import type { TownModel } from './model';
import type { ResidentStatus, ResidentView } from './types';

/** 0: a lit window (a very big town from far off), 1: an instanced figure (the town and its streets), 2: a full
 *  character (up close). */
export type Lod = 0 | 1 | 2;

/** Camera distances, in metres, where a resident changes tier, and the band that keeps it from flickering. The
 *  town's own view stays inside FAR_M, so everyone shows at their desk from the first look. */
export const NEAR_M = 25;
export const FAR_M = 520;
export const BAND = 0.15;
/** At most this many full characters at once. */
export const MAX_FULL = 24;

/** What a resident is doing, as a body: typing at its desk, a hand up for the owner, coffee when idle, talking to
 *  someone it walked over to. */
export type Pose = 'type' | 'lean' | 'sleep' | 'wait' | 'raise' | 'coffee' | 'talk' | 'blocked' | 'away';

export type Pane = 'busy' | 'idle' | 'resting' | 'needs' | 'blocked' | 'dark';

export interface ResidentNode {
  key: string;
  id: string;
  /** The name its looks are drawn from. */
  name: string;
  lod: Lod;
  x: number;
  z: number;
  yaw: number;
  pose: Pose;
  hue: string;
  seed: number;
  kind: 'session' | 'helper';
  role?: string;
  /** Lower draws first when labels compete for room. */
  priority: number;
}

export interface HomeNode {
  key: string;
  id: string;
  x: number;
  z: number;
  hue: string;
  district: string;
  seed: number;
  /** Each helper's item, by seat, for its desk card. */
  items: string[];
  /** The session's own window, then one pane per helper, by seat. */
  panes: Pane[];
  /** Raise a "!" over the roof: the session has questions for the owner. */
  bang: boolean;
  /** The mailbox flag: letters wait. */
  flag: boolean;
}

export interface BlockNode {
  key: string;
  id: string;
  x: number;
  z: number;
}

export interface SceneSpec {
  residents: Map<string, ResidentNode>;
  homes: Map<string, HomeNode>;
  blocks: Map<string, BlockNode>;
}

export interface ViewState {
  /** The camera, in world metres. */
  cam: { x: number; y: number; z: number };
  selected: string | null;
  /** Each resident's tier last frame, for the hysteresis band. */
  tiers: Map<string, Lod>;
  /** Residents over at another's place to talk: where they stand and whom they face. */
  visits?: Map<string, { x: number; z: number; yaw: number }>;
}

/** The tier at camera distance `d`, given the tier it had: a change needs a move past the band. */
export function tierOf(prev: Lod | undefined, d: number): Lod {
  const near = prev === 2 ? NEAR_M * (1 + BAND) : prev === undefined ? NEAR_M : NEAR_M * (1 - BAND);
  const far = prev === 0 ? FAR_M * (1 - BAND) : prev === undefined ? FAR_M : FAR_M * (1 + BAND);
  return d < near ? 2 : d < far ? 1 : 0;
}

export function paneOf(r: ResidentView): Pane {
  if (r.block) return 'blocked';
  if ((r.needs_you ?? 0) > 0) return 'needs';
  return paneByStatus[r.status];
}

const paneByStatus: Record<ResidentStatus, Pane> = { busy: 'busy', idle: 'idle', resting: 'resting', waiting: 'idle', limited: 'blocked', dark: 'dark', parked: 'resting' };

const poseByStatus: Record<ResidentStatus, Pose> = { busy: 'type', idle: 'lean', resting: 'sleep', waiting: 'wait', limited: 'blocked', dark: 'away', parked: 'sleep' };


/** The scene for `model` seen from `view`. */
export function specOf(model: TownModel, view: ViewState): SceneSpec {
  const residents = new Map<string, ResidentNode>();
  const homes = new Map<string, HomeNode>();
  const blocks = new Map<string, BlockNode>();
  const hueOf = (district: string) => model.districts.get(district)?.hue ?? '#8A8F98';
  const sessions = [...model.residents.values()].filter((r) => r.kind === 'session' && r.lot).sort((a, b) => a.id.localeCompare(b.id));
  for (const s of sessions) {
    const helpers = model.helpersOf(s.id);
    homes.set(`home:${s.id}`, {
      key: `home:${s.id}`, id: s.id, x: s.lot!.x, z: s.lot!.z, hue: hueOf(s.district), district: s.district, seed: s.look_seed ?? 0,
      items: helpers.map((h) => h.work ?? ''),
      panes: [paneOf(s), ...helpers.map(paneOf)], bang: (s.needs_you ?? 0) > 0, flag: (s.letters ?? 0) > 0,
    });
    // a question for the owner: a session still at work keeps working, its tag and window carrying the hand; one
    // that has stopped for it waits with its hand up. The owner's door counts them all
    const waits = (s.needs_you ?? 0) > 0 && s.status !== 'dark' && s.status !== 'busy';
    const pose: Pose = waits ? 'raise' : s.block ? 'blocked' : poseByStatus[s.status];
    residents.set(`res:${s.id}`, node(s, 'session', porchAt(s.lot!), 0, pose, hueOf(s.district), view));
    let cups = 0;
    for (const h of helpers) {
      // an idle helper has a coffee in the corner of its home; one at work sits at its stall
      const idle = !h.block && (h.status === 'idle' || h.status === 'waiting') && !(h.needs_you ?? 0);
      const at = idle ? coffeeAt(s.lot!, cups++) : { ...seatAt(s.lot!, h.seat ?? 0), yaw: 0 };
      const pose: Pose = (h.needs_you ?? 0) > 0 && h.status !== 'busy' ? 'raise' : h.block ? 'blocked' : idle ? 'coffee' : poseByStatus[h.status];
      residents.set(`res:${h.id}`, node(h, 'helper', at, at.yaw, pose, hueOf(s.district), view));
    }
  }
  // someone talking walks over: it stands by the one it talks to while the words show
  for (const [id, v] of view.visits ?? []) {
    const n = residents.get(`res:${id}`);
    if (n) Object.assign(n, { x: v.x, z: v.z, yaw: v.yaw, pose: 'talk' as Pose });
  }
  // the dark don't stand anywhere: their home is dark
  for (const [k, n] of residents) if (n.pose === 'away') residents.delete(k);
  capFull(residents, view);
  for (const b of model.blocks.values()) {
    const d = b.district ? model.districts.get(b.district) : undefined;
    if (d) blocks.set(`blk:${b.id}`, { key: `blk:${b.id}`, id: b.id, x: d.x - 4, z: d.z + 10.4 });
  }
  return { residents, homes, blocks };
}

function node(r: ResidentView, kind: 'session' | 'helper', at: { x: number; z: number }, yaw: number, pose: Pose, hue: string, view: ViewState): ResidentNode {
  const key = `res:${r.id}`;
  const d = Math.hypot(view.cam.x - at.x, view.cam.y, view.cam.z - at.z);
  const priority = (r.needs_you ?? 0) > 0 ? 0 : view.selected === r.id ? 1 : r.block ? 2 : kind === 'session' && r.status === 'busy' ? 3 : kind === 'session' ? 4 : 5;
  // the selected resident is always drawn in full, wherever the camera is
  const lod: Lod = view.selected === r.id ? 2 : tierOf(view.tiers.get(key), d);
  return { key, id: r.id, name: r.full_name ?? r.name, lod, x: at.x, z: at.z, yaw, pose, hue, seed: r.look_seed ?? 0, kind, role: r.role, priority };
}

/** Keeps at most MAX_FULL full characters: the nearest, with the selected one always among them. */
function capFull(residents: Map<string, ResidentNode>, view: ViewState) {
  const full = [...residents.values()].filter((n) => n.lod === 2);
  if (full.length <= MAX_FULL) return;
  const dist = (n: ResidentNode) => (n.id === view.selected ? -1 : Math.hypot(view.cam.x - n.x, view.cam.z - n.z));
  full.sort((a, b) => dist(a) - dist(b));
  for (const n of full.slice(MAX_FULL)) n.lod = 1;
}

export interface SpecPatch<T> {
  add: T[];
  update: T[];
  remove: string[];
}

/** What changed between two maps of nodes, by key; a node is updated when any field differs. */
export function diff<T extends { key: string }>(prev: Map<string, T>, next: Map<string, T>): SpecPatch<T> {
  const add: T[] = [],
    update: T[] = [],
    remove: string[] = [];
  for (const [k, n] of next) {
    const p = prev.get(k);
    if (!p) add.push(n);
    else if (!same(p, n)) update.push(n);
  }
  for (const k of prev.keys()) if (!next.has(k)) remove.push(k);
  return { add, update, remove };
}

function same(a: object, b: object): boolean {
  const ka = Object.keys(a);
  if (ka.length !== Object.keys(b).length) return false;
  for (const k of ka) {
    const x = (a as Record<string, unknown>)[k],
      y = (b as Record<string, unknown>)[k];
    if (Array.isArray(x) && Array.isArray(y)) {
      if (x.length !== y.length || x.some((v, i) => v !== y[i])) return false;
    } else if (x !== y) return false;
  }
  return true;
}
