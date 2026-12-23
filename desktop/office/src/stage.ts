// The stage: the three.js scene, a character per roommate and helper, and the cues acted out on it. It reads
// the room model the controller keeps (`roster.ts`); it never talks to loom itself.
import * as THREE from 'three';
import { OrbitControls } from 'three/addons/controls/OrbitControls.js';
import { CSS2DRenderer } from 'three/addons/renderers/CSS2DRenderer.js';
import { RoomEnvironment } from 'three/addons/environments/RoomEnvironment.js';
import { RigCache, disposeRig, makeRig, setOutline, type Rig } from './characters';
import { Effects } from './effects';
import { lookOf } from './look';
import { makeGeometries, makeMaterials, disposeKit, type Kit } from './materials';
import { makeTextures } from './textures';
import {
  coffeeEnd, dist, doorQueueEnd, entranceEnd, floorOf, lotAt, pathLength, pathPoint, podsOf, route, seatEnd, seatOf,
  teammateEnd, visitDoorEnd, visitEnd, DOOR_QUEUE, type End, type Floor, type Point,
} from './layout';
import { FADE_HALF, SEATED, ease, eyeOpen, fadeAt, follow, poseTargets, walkSpeed, type Joints, type Pose } from './motion';
import { YOU, helperIn, mateOf, needsYouTotal, poseOf, wantsCoffee, wantsDoor, type Cue, type Mate, type Room } from './roster';
import { World, type LotState } from './world';

/** At most this many roommates walk at once; another request flies as an envelope. */
export const MAX_WALKERS = 4;
const BUBBLE_SECS = 3.4;
const VISIT_SECS = 3.4;
const LIFT = 1.9;
/** Helper tags show only this close, or for the hovered roommate's team. */
const HELPER_TAGS_WITHIN = 17;
/** In a room of more than NAMES_CROWD roommates seen from farther than NAMES_ALL_WITHIN, idle and quiet ones
 *  hide their names unless they need the owner or are hovered. */
const NAMES_ALL_WITHIN = 40;
const NAMES_CROWD = 8;
/** The speech bubble's offset above its tag's centre, as office.css draws it. */
const BUBBLE_RISE = 24;
/** Pixels between two name tags once they are pulled apart. */
const TAG_GAP = 4;
/** Extra room kept around a speech bubble, for its tail and pop-in. */
const BUBBLE_PAD = 8;

type Place = 'seat' | 'walking' | 'visit' | 'door' | 'coffee';

interface Walk {
  pts: Point[];
  len: number;
  d: number;
  v: number;
  face?: number;
  then?: () => void;
}

interface Actor {
  handle: string;
  /** The session it belongs to; itself for a roommate. */
  lead: string;
  isLead: boolean;
  isYou: boolean;
  hue: string;
  rig: Rig;
  pos: Point;
  rot: number;
  place: Place;
  /** Helper seat 0-5, -1 for a roommate's own desk. */
  seat: number;
  walk: Walk | null;
  fade: { t: number; done: boolean; then: () => void } | null;
  trail: boolean;
  bubble: string;
  bubbleUntil: number;
  waveUntil: number;
  hop: number;
  drop: number;
  phase: number;
  beat: number;
  j: Partial<Record<keyof Joints | 'lift' | 'turn' | 'labelY', number>>;
  doorSpot: number;
  coffeeSpot: number;
  pendingCoffee: number;
  leaving: boolean;
  appear: boolean;
  vanish: boolean;
  opacity: number;
  carried: boolean;
  lookAt: Actor | null;
  visitUntil: number;
  visitTo: Actor | null;
  visitFrom: End | null;
  shownTag: string;
  shownBubble: string;
  /** The tag's measured size in pixels (0 until measured) and how far it is lifted to clear other tags. */
  tagW: number;
  tagH: number;
  tagLift: number;
  bubW: number;
  bubH: number;
}

interface Placed {
  x0: number;
  x1: number;
  y0: number;
  y1: number;
}

export interface StageOptions {
  reduced: boolean;
  night: boolean;
  /** Local hour for the light look's sun. */
  hour: number;
  /** The room's wall clock in ms, for asks and dozing. */
  clock: () => number;
}

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!);
const firstWords = (t: string) => (t.length > 58 ? `${t.slice(0, 56).replace(/\s+\S*$/, '')}…` : t);
const vendor = (rt?: string) => (rt === 'codex' ? 'Codex' : rt === 'claude' ? 'Claude' : '');

export class Stage {
  readonly renderer: THREE.WebGLRenderer;
  readonly labels = new CSS2DRenderer();
  readonly scene = new THREE.Scene();
  readonly camera = new THREE.PerspectiveCamera(30, 1, 0.5, 400);
  readonly controls: OrbitControls;
  readonly kit: Kit;
  floor!: Floor;
  pods = new Set<number>();
  hovered: string | null = null;
  selected: string | null = null;
  /** Seconds of stage time. */
  t = 0;
  private cache = new RigCache();
  private world: World | null = null;
  private fx: Effects;
  private actors = new Map<string, Actor>();
  private you: Actor | null = null;
  private room: Room | null = null;
  private camAnim: { p0: THREE.Vector3; t0: THREE.Vector3; p1: THREE.Vector3; t1: THREE.Vector3; u: number; dur: number } | null = null;
  private pmrem: THREE.PMREMGenerator;
  private envMap: THREE.Texture;
  private carrying: Actor | null = null;
  private boardCount = -1;

  constructor(
    readonly host: HTMLElement,
    public opts: StageOptions,
  ) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, preserveDrawingBuffer: true, powerPreference: 'high-performance' });
    this.renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    this.renderer.shadowMap.enabled = true;
    this.renderer.shadowMap.type = THREE.PCFSoftShadowMap;
    this.renderer.toneMapping = THREE.ACESFilmicToneMapping;
    this.renderer.domElement.className = 'office-canvas';
    host.appendChild(this.renderer.domElement);
    this.labels.domElement.className = 'office-labels';
    host.appendChild(this.labels.domElement);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    Object.assign(this.controls, { enableDamping: true, dampingFactor: 0.08, minPolarAngle: 0.45, maxPolarAngle: 1.18, screenSpacePanning: false });
    this.controls.mouseButtons = { LEFT: THREE.MOUSE.ROTATE, MIDDLE: THREE.MOUSE.DOLLY, RIGHT: THREE.MOUSE.PAN };
    this.pmrem = new THREE.PMREMGenerator(this.renderer);
    this.envMap = this.pmrem.fromScene(new RoomEnvironment(), 0.04).texture;
    this.scene.environment = this.envMap;
    const T = makeTextures();
    this.kit = { T, M: makeMaterials(T), G: makeGeometries() };
    this.fx = new Effects(this.kit, this.scene);
  }

  /** Draw calls in the last frame, for the fps readout. */
  get calls() {
    return this.renderer.info.render.calls;
  }

  get characters() {
    return this.actors.size;
  }

  get camDistance() {
    return this.camera.position.distanceTo(this.controls.target);
  }

  resize() {
    const w = this.host.clientWidth || 1,
      h = this.host.clientHeight || 1;
    this.renderer.setSize(w, h);
    this.labels.setSize(w, h);
    this.camera.aspect = w / h;
    this.camera.updateProjectionMatrix();
  }

  // ---- the room ----

  /** Lays out the floor for the room's spots and desks; a floor with other lots rebuilds the office. */
  setRoom(room: Room) {
    this.room = room;
    const floor = floorOf(room.spots, [...room.mates.map((m) => m.desk), ...room.held.map((d) => d.desk)]);
    const same = !!this.world && floor.lots.length === this.floor.lots.length && floor.lots.every((l, i) => dist(l, this.floor.lots[i]) < 0.01);
    if (!same) this.rebuild(floor);
    this.sync(same);
  }

  private rebuild(floor: Floor) {
    if (this.world) {
      this.scene.remove(this.world.group);
      this.world.dispose(this.scene);
    }
    for (const a of this.actors.values()) this.removeActor(a);
    if (this.you) this.removeActor(this.you);
    this.floor = floor;
    this.world = new World(this.kit, floor);
    this.scene.add(this.world.group);
    this.world.setTheme({ night: this.opts.night, hour: this.opts.hour }, this.scene, this.renderer);
    this.you = this.makeActor(YOU, YOU, '#6B7280', undefined, true);
    this.you.pos = { x: floor.ownerSeat.x, z: floor.ownerSeat.z };
    this.you.rot = 0;
    this.you.rig.labels.tag.innerHTML = '<b>You</b>';
  }

  /** The lot a roommate's desk is at; a desk off every lot (only until the next read) takes the nearest. */
  private lotOf(m: Mate): number {
    const at = lotAt(this.floor, m.desk);
    if (at >= 0) return at;
    let best = 0;
    this.floor.lots.forEach((l, i) => {
      if (dist(l, m.desk) < dist(this.floor.lots[best], m.desk)) best = i;
    });
    return best;
  }

  /** Characters for everyone in the room: new ones appear at their seat (`animate` false) or are left for an
   *  arrive cue; ones the room no longer has leave at once. */
  private sync(keep: boolean) {
    const room = this.room!;
    const want = new Set<string>();
    for (const m of room.mates) {
      want.add(m.handle);
      for (const h of m.helpers) want.add(h.handle);
    }
    for (const a of [...this.actors.values()]) if (!want.has(a.handle) && !a.leaving) this.removeActor(a);
    for (const m of room.mates) {
      const lot = this.lotOf(m);
      let a = this.actors.get(m.handle);
      if (!a) {
        a = this.makeActor(m.handle, m.handle, m.hue);
        this.seatActor(a, lot);
        if (wantsDoor(m, this.opts.clock())) this.placeAtDoor(a);
      }
      for (const h of m.helpers) {
        if (this.actors.has(h.handle)) continue;
        const ha = this.makeActor(h.handle, m.handle, m.hue, h.kind);
        ha.seat = h.seat;
        this.seatActor(ha, lot);
        if (wantsCoffee(h)) this.placeAtCoffee(ha);
      }
    }
    this.refreshPods();
    this.world!.setSteam(room.mates.filter((_, i) => i % 3 !== 2).map((m) => this.lotOf(m)), this.scene);
    if (!keep) this.fit(false);
  }

  /** Lots with a desk: the roommates' and the pinned desks of sessions away. */
  private takenLots(room: Room): number[] {
    return [...room.mates.map((m) => this.lotOf(m)), ...room.held.map((d) => lotAt(this.floor, d.desk))];
  }

  private makeActor(handle: string, lead: string, hue: string, kind?: string, isYou = false): Actor {
    const look = lookOf(handle, hue, kind);
    const rig = makeRig(this.kit, this.cache, look, kind);
    const h = [...handle].reduce((n, c) => (n * 31 + c.charCodeAt(0)) >>> 0, 7);
    const a: Actor = {
      handle, lead, isLead: !kind && !isYou, isYou, hue, rig,
      pos: { x: 0, z: 0 }, rot: 0, place: 'seat', seat: -1, walk: null, fade: null, trail: false,
      bubble: '', bubbleUntil: -1, waveUntil: -1, hop: 0, drop: 0, phase: (h % 100) / 16, beat: 1 + (h % 37) / 9, j: {},
      doorSpot: -1, coffeeSpot: -1, pendingCoffee: -1, leaving: false, appear: false, vanish: false, opacity: 1,
      carried: false, lookAt: null, visitUntil: -1, visitTo: null, visitFrom: null, shownTag: '', shownBubble: '',
      tagW: 0, tagH: 0, tagLift: 0, bubW: 0, bubH: 0,
    };
    rig.root.traverse((o) => {
      if (o instanceof THREE.Mesh) o.userData.actor = handle;
    });
    this.scene.add(rig.root);
    if (isYou) return a;
    this.actors.set(handle, a);
    return a;
  }

  private removeActor(a: Actor) {
    this.scene.remove(a.rig.root);
    disposeRig(a.rig);
    this.actors.delete(a.handle);
    for (const o of this.actors.values()) if (o.lookAt === a) o.lookAt = null;
  }

  private seatActor(a: Actor, lot: number) {
    const s = seatOf(this.floor, lot, a.seat);
    a.pos = { x: s.x, z: s.z };
    a.rot = s.rot;
    a.place = 'seat';
    a.doorSpot = -1;
    a.coffeeSpot = -1;
  }

  private placeAtDoor(a: Actor) {
    const k = this.freeDoorSpot();
    const q = this.floor.doorQueue[k];
    a.doorSpot = k;
    a.pos = { x: q.x, z: q.z };
    a.rot = q.rot;
    a.place = 'door';
  }

  private placeAtCoffee(a: Actor) {
    const k = this.freeCoffeeSpot();
    if (k < 0) return;
    const c = this.floor.coffee[k];
    a.coffeeSpot = k;
    a.pos = { x: c.x, z: c.z };
    a.rot = c.rot;
    a.place = 'coffee';
  }

  private freeDoorSpot() {
    const used = new Set([...this.actors.values()].map((a) => a.doorSpot));
    for (let i = 0; i < DOOR_QUEUE; i++) if (!used.has(i)) return i;
    return DOOR_QUEUE - 1;
  }

  private freeCoffeeSpot() {
    const used = new Set([...this.actors.values()].map((a) => a.coffeeSpot));
    for (let i = 0; i < this.floor.coffee.length; i++) if (!used.has(i)) return i;
    return -1;
  }

  private mate(a: Actor): Mate | undefined {
    return this.room ? mateOf(this.room, a.lead) : undefined;
  }

  private lotOfActor(a: Actor): number {
    const m = this.mate(a);
    return m ? this.lotOf(m) : 0;
  }

  /** Where the actor stands now, as a walk's start. */
  private here(a: Actor): End {
    if (a.place === 'door' && a.doorSpot >= 0) return doorQueueEnd(this.floor, a.doorSpot);
    if (a.place === 'coffee' && a.coffeeSpot >= 0) return coffeeEnd(this.floor, a.coffeeSpot);
    if (a.place === 'visit' && a.visitFrom) return a.visitFrom;
    if (a.place === 'seat') return seatEnd(this.floor, this.lotOfActor(a), a.seat);
    return { pt: { ...a.pos } };
  }

  private homeEnd(a: Actor): End {
    return seatEnd(this.floor, this.lotOfActor(a), a.seat);
  }

  /** Walks by the aisles, or under reduced motion fades out and back in at the end. */
  private walkTo(a: Actor, from: End, to: End, then?: () => void) {
    if (this.opts.reduced) {
      a.walk = null;
      a.fade = {
        t: 0,
        done: false,
        then: () => {
          a.pos = { ...to.pt };
          if (to.face !== undefined) a.rot = to.face;
          then?.();
        },
      };
      return;
    }
    const pts = route(this.floor, from, to);
    a.walk = { pts, len: pathLength(pts), d: 0, v: 0, face: to.face, then };
  }

  private goHome(a: Actor) {
    const from = this.here(a);
    if (a.visitTo?.lookAt === a) a.visitTo.lookAt = null;
    a.visitTo = null;
    a.visitFrom = null;
    a.coffeeSpot = -1;
    a.doorSpot = -1;
    a.trail = false;
    a.place = 'walking';
    this.walkTo(a, from, this.homeEnd(a), () => this.seatActor(a, this.lotOfActor(a)));
  }

  private goDoor(a: Actor) {
    const from = this.here(a);
    const k = this.freeDoorSpot();
    a.doorSpot = k;
    a.place = 'walking';
    a.trail = true;
    this.walkTo(a, from, doorQueueEnd(this.floor, k), () => {
      a.place = 'door';
      a.trail = false;
      a.rot = this.floor.doorQueue[k].rot;
    });
  }

  private goCoffee(a: Actor) {
    const k = this.freeCoffeeSpot();
    if (k < 0) return;
    const from = this.here(a);
    a.coffeeSpot = k;
    a.place = 'walking';
    this.walkTo(a, from, coffeeEnd(this.floor, k), () => {
      a.place = 'coffee';
      a.rot = this.floor.coffee[k].rot;
    });
  }

  private walkers() {
    let n = 0;
    for (const a of this.actors.values()) if (a.walk && a.isLead) n++;
    return n;
  }

  private headOf(a: Actor) {
    return () => new THREE.Vector3(a.pos.x, (a.isYou ? 1.3 : 1.5) * a.rig.scale, a.pos.z);
  }

  private say(a: Actor, text: string, secs = BUBBLE_SECS) {
    a.bubble = text;
    a.bubbleUntil = this.t + secs;
  }

  /** Where a visitor stands to talk to `to`. */
  private visitOf(to: Actor): End {
    if (to.place === 'door' && to.doorSpot >= 0) return visitDoorEnd(this.floor, to.doorSpot);
    return visitEnd(this.floor, this.lotOfActor(to), to.seat);
  }

  /** Acts out what the feed said happened. */
  cue(cues: Cue[]) {
    for (const c of cues) this.cueOne(c);
  }

  private cueOne(c: Cue) {
    const actor = (h?: string | null) => (h === YOU ? this.you : h ? this.actors.get(h) : undefined) ?? undefined;
    switch (c.kind) {
      case 'talk': {
        const from = actor(c.from),
          to = actor(c.to);
        if (!from || !to) return;
        const free = (from.place === 'seat' || from.place === 'door') && !from.walk && !from.carried && !from.fade;
        if (!free || this.walkers() >= MAX_WALKERS) {
          this.say(from, c.text);
          this.fx.envelope(this.headOf(from), this.headOf(to), false, () => (to.hop = 1));
          return;
        }
        const start = this.here(from),
          target = this.visitOf(to);
        from.doorSpot = -1;
        this.say(from, c.text, 99);
        from.place = 'walking';
        from.trail = true;
        this.walkTo(from, start, target, () => {
          from.place = 'visit';
          from.trail = false;
          from.visitFrom = target;
          from.visitTo = to;
          from.visitUntil = this.t + VISIT_SECS;
          this.say(from, c.text, VISIT_SECS);
          to.hop = 1;
          to.lookAt = from;
        });
        return;
      }
      case 'say': {
        const from = actor(c.from);
        if (!from) return;
        this.say(from, c.text);
        const to = actor(c.to);
        if (to) this.fx.envelope(this.headOf(from), this.headOf(to), false, () => (to.hop = 1));
        return;
      }
      case 'envelope': {
        const from = actor(c.from);
        if (!from) return;
        const to = c.to ? actor(c.to) : undefined;
        const door = teammateEnd(this.floor).pt;
        this.fx.envelope(this.headOf(from), to ? this.headOf(to) : () => new THREE.Vector3(door.x, 1.4, door.z), !!c.owner, () => {
          if (to) to.hop = 1;
        });
        return;
      }
      case 'broadcast': {
        const from = actor(c.from);
        const lead = from ? this.mate(from) : undefined;
        if (!from || !lead) return;
        this.say(from, c.text);
        const order = lead.near.map((h) => this.actors.get(h)).filter((a): a is Actor => !!a);
        this.fx.ring({ ...from.pos }, order.map((a) => ({ hop: () => (a.hop = 1), at: () => a.pos })));
        return;
      }
      case 'ask': {
        const from = actor(c.from);
        if (!from || !this.you) return;
        this.say(from, c.text, 3.5);
        this.fx.envelope(this.headOf(from), this.headOf(this.you), true);
        return;
      }
      case 'arrive': {
        const at = this.room ? helperIn(this.room, c.helper) : undefined;
        if (!at || this.actors.has(c.helper)) return;
        const a = this.makeActor(c.helper, at.lead.handle, at.lead.hue, at.helper.kind);
        a.seat = at.helper.seat;
        a.pos = { ...this.floor.entrance };
        a.place = 'walking';
        a.opacity = 0;
        a.appear = true;
        const lot = this.lotOf(at.lead);
        this.walkTo(a, entranceEnd(this.floor), seatEnd(this.floor, lot, a.seat), () => this.seatActor(a, lot));
        this.refreshPods();
        return;
      }
      case 'leave': {
        const a = actor(c.helper);
        if (!a) return;
        a.waveUntil = this.t + 1.3;
        a.leaving = true;
        return;
      }
      case 'status': {
        const a = actor(c.who);
        if (!a) return;
        a.hop = Math.max(a.hop, 0.6);
        const h = this.room ? helperIn(this.room, c.who)?.helper : undefined;
        if (h && wantsCoffee(h)) a.pendingCoffee = this.t + 0.6;
        if (h && !wantsCoffee(h) && a.place === 'coffee') this.goHome(a);
        return;
      }
      case 'desk': {
        const a = actor(c.who);
        if (!a || a.carried) return;
        this.moveTeam(a, c.from);
        this.refreshPods();
        return;
      }
      case 'reload':
        return;
    }
  }

  /** A roommate whose desk moved walks to it, and its helpers walk to their new seats. */
  private moveTeam(lead: Actor, fromDesk: Point) {
    const fromLot = lotAt(this.floor, fromDesk);
    const toLot = this.lotOfActor(lead);
    if (lead.place === 'seat') {
      lead.place = 'walking';
      this.walkTo(lead, seatEnd(this.floor, fromLot, -1), seatEnd(this.floor, toLot, -1), () => this.seatActor(lead, toLot));
    }
    for (const a of this.actors.values()) {
      if (a.lead !== lead.handle || a.isLead || a.place !== 'seat') continue;
      a.place = 'walking';
      this.walkTo(a, seatEnd(this.floor, fromLot, a.seat), seatEnd(this.floor, toLot, a.seat), () => this.seatActor(a, toLot));
    }
  }

  private refreshPods() {
    if (!this.room || !this.world) return;
    const room = this.room;
    this.pods = podsOf(this.floor, this.takenLots(room), !!this.carrying);
    this.world.setPods(this.pods, (lot) => room.mates.find((m) => this.lotOf(m) === lot)?.helpers.length ?? 0);
  }

  // ---- carrying a roommate ----

  /** The roommate (or helper) under a screen point. */
  pick(clientX: number, clientY: number): string | null {
    const ray = this.rayAt(clientX, clientY);
    const meshes: THREE.Object3D[] = [];
    for (const a of this.actors.values()) if (a.opacity > 0.5) for (const m of a.rig.meshes) meshes.push(m);
    const hit = ray.intersectObjects(meshes, false)[0];
    return (hit?.object.userData.actor as string | undefined) ?? null;
  }

  private rayAt(clientX: number, clientY: number) {
    const r = this.renderer.domElement.getBoundingClientRect();
    const ndc = new THREE.Vector2(((clientX - r.left) / r.width) * 2 - 1, -((clientY - r.top) / r.height) * 2 + 1);
    const ray = new THREE.Raycaster();
    ray.setFromCamera(ndc, this.camera);
    return ray;
  }

  floorAt(clientX: number, clientY: number): Point | null {
    const p = new THREE.Vector3();
    return this.rayAt(clientX, clientY).ray.intersectPlane(new THREE.Plane(new THREE.Vector3(0, 1, 0), 0), p) ? { x: p.x, z: p.z } : null;
  }

  /** The roommate a handle is carried as: a helper's drag carries its session. */
  leadHandle(handle: string): string {
    return this.actors.get(handle)?.lead ?? handle;
  }

  canCarry(handle: string): boolean {
    const a = this.actors.get(handle);
    return !!a && a.isLead && !a.walk && !a.fade && (a.place === 'seat' || a.place === 'door');
  }

  beginCarry(handle: string) {
    const a = this.actors.get(handle);
    if (!a) return;
    a.carried = true;
    this.carrying = a;
    this.refreshPods();
    this.fx.showPods([...this.pods].map((i) => this.floor.lots[i]));
  }

  /** Moves the carried roommate over a floor point. */
  carryOver(p: Point) {
    if (this.carrying) this.carrying.pos = { ...p };
  }

  aim(lot: number, hears: string[]) {
    const at = (h: string) => {
      const m = this.room ? mateOf(this.room, h) : undefined;
      return m ? this.floor.lots[this.lotOf(m)] : null;
    };
    this.fx.aim(this.floor.lots[lot], hears.map(at).filter((p): p is Point => !!p));
  }

  /** Ends a carry: the roommate lands at its (possibly new) desk with a bounce and a puff; the one it swapped
   *  with walks to the old desk. Cancelled, it goes back where it was. */
  endCarry(landed: { who: string; swap?: string; fromDesk: Point } | null) {
    const a = this.carrying;
    this.carrying = null;
    this.fx.showPods(null);
    this.fx.clearAim();
    if (!a) return;
    a.carried = false;
    a.drop = 1;
    const lot = this.lotOfActor(a);
    this.seatActor(a, lot);
    if (!this.opts.reduced) this.fx.puff(seatOf(this.floor, lot, -1));
    if (!landed) return this.refreshPods();
    const fromLot = lotAt(this.floor, landed.fromDesk);
    for (const h of this.actors.values()) {
      if (h.lead !== a.handle || h.isLead) continue;
      if (h.place !== 'seat') continue;
      h.place = 'walking';
      this.walkTo(h, seatEnd(this.floor, fromLot, h.seat), seatEnd(this.floor, lot, h.seat), () => this.seatActor(h, lot));
    }
    const other = landed.swap ? this.actors.get(landed.swap) : undefined;
    if (other) this.moveTeam(other, this.floor.lots[lot]);
    this.refreshPods();
  }

  // ---- camera ----

  /** Frames the pods in use and the owner's board; `animate` eases there from where the camera is. */
  fit(animate = true) {
    const { pos, target } = this.fitView();
    if (animate) this.fly(pos, target, 0.8);
    else this.jump(pos, target);
  }

  private fitView() {
    const f = this.floor,
      b = f.bounds,
      polar = 0.86,
      az = 0.42;
    let x0 = Infinity,
      x1 = -Infinity,
      z0 = Infinity,
      z1 = -Infinity;
    const taken = this.room ? new Set(this.takenLots(this.room)) : new Set<number>();
    for (const i of this.pods) {
      if (!taken.has(i)) continue;
      const l = f.lots[i];
      x0 = Math.min(x0, l.x - 2.7);
      x1 = Math.max(x1, l.x + 2.7);
      z0 = Math.min(z0, l.z - 3.2);
      z1 = Math.max(z1, l.z + 2.3);
    }
    // the occupied area: the pods in use, wherever someone stands (the door, the coffee corner), and the owner's board
    for (const a of this.actors.values()) {
      x0 = Math.min(x0, a.pos.x - 1);
      x1 = Math.max(x1, a.pos.x + 1);
      z0 = Math.min(z0, a.pos.z - 1);
      z1 = Math.max(z1, a.pos.z + 1);
    }
    if (!Number.isFinite(x0)) ({ x0, x1, z0, z1 } = b);
    x1 = Math.max(x1, f.boardRight);
    z0 = Math.min(z0, b.z0 + 0.4);
    const target = new THREE.Vector3((x0 + x1) / 2, 0.8, (z0 + z1) / 2);
    const cam = this.camera.clone();
    const place = (d: number) => {
      cam.position.set(target.x + d * Math.sin(polar) * Math.sin(az), target.y + d * Math.cos(polar), target.z + d * Math.sin(polar) * Math.cos(az));
      cam.lookAt(target);
      cam.updateMatrixWorld();
    };
    const corners: THREE.Vector3[] = [];
    for (const x of [x0, x1]) for (const z of [z0, z1]) for (const y of [0, 2.2]) corners.push(new THREE.Vector3(x, y, z));
    const fits = (d: number) => {
      place(d);
      return corners.every((c) => {
        const p = c.clone().project(cam);
        return Math.abs(p.x) < 0.98 && p.y < 0.9 && p.y > -0.86;
      });
    };
    let lo = 5,
      hi = 200;
    for (let i = 0; i < 30; i++) {
      const mid = (lo + hi) / 2;
      if (fits(mid)) hi = mid;
      else lo = mid;
    }
    place(hi);
    return { pos: cam.position.clone(), target };
  }

  private jump(pos: THREE.Vector3, target: THREE.Vector3) {
    this.camAnim = null;
    this.camera.position.copy(pos);
    this.controls.target.copy(target);
    this.controls.update();
  }

  private fly(pos: THREE.Vector3, target: THREE.Vector3, dur: number) {
    if (this.opts.reduced) return this.jump(pos, target);
    this.camAnim = { p0: this.camera.position.clone(), t0: this.controls.target.clone(), p1: pos.clone(), t1: target.clone(), u: 0, dur };
  }

  /** The 2.4 s fly-in from high and to the side on open; none under reduced motion. */
  intro() {
    const end = this.fitView();
    if (this.opts.reduced) return this.jump(end.pos, end.target);
    const sph = new THREE.Spherical().setFromVector3(end.pos.clone().sub(end.target));
    sph.radius *= 1.9;
    sph.phi *= 0.55;
    sph.theta += 0.85;
    this.jump(end.target.clone().add(new THREE.Vector3().setFromSpherical(sph)), end.target);
    this.fly(end.pos, end.target, 2.4);
  }

  /** Eases the camera in to a roommate. */
  focus(handle: string, distance = 10.5) {
    const a = this.actors.get(handle);
    if (!a) return;
    const tgt = new THREE.Vector3(a.pos.x, 1.0, a.pos.z);
    const off = this.camera.position.clone().sub(this.controls.target).setLength(distance);
    this.fly(tgt.clone().add(off), tgt, 0.9);
  }

  cancelCamera() {
    this.camAnim = null;
  }

  // ---- theme ----

  setTheme(night: boolean, hour: number) {
    this.opts.night = night;
    this.opts.hour = hour;
    this.world?.setTheme({ night, hour }, this.scene, this.renderer);
  }

  // ---- the frame ----

  /** Advances everything by `dt` seconds. */
  step(dt: number) {
    const room = this.room;
    if (!room || !this.world) return;
    this.t += dt;
    const now = this.opts.clock();
    for (const a of [...this.actors.values()]) {
      if (a.walk) this.stepWalk(a, dt);
      if (a.place === 'visit' && this.t >= a.visitUntil) this.goHome(a);
      const m = this.mate(a);
      if (a.isLead && m && !a.walk && !a.carried && !a.fade) {
        if (a.place === 'seat' && wantsDoor(m, now)) this.goDoor(a);
        else if (a.place === 'door' && !wantsDoor(m, now)) this.goHome(a);
      }
      if (!a.isLead && m) {
        const h = m.helpers.find((x) => x.handle === a.handle);
        const due = a.pendingCoffee > 0 && this.t >= a.pendingCoffee;
        if (h && due && a.place === 'seat' && wantsCoffee(h)) {
          a.pendingCoffee = -1;
          this.goCoffee(a);
        }
        if (a.leaving && a.waveUntil <= this.t && !a.walk && !a.fade && a.place !== 'walking') {
          a.place = 'walking';
          this.walkTo(a, this.here(a), entranceEnd(this.floor), () => (a.vanish = true));
        }
      }
      if (a.leaving && a.vanish && a.opacity <= 0.01) {
        this.removeActor(a);
        continue;
      }
      this.animate(a, dt);
    }
    if (this.you) {
      this.you.lookAt = [...this.actors.values()].find((a) => a.place === 'door') ?? null;
      this.animate(this.you, dt);
    }
    this.fx.step(dt, this.opts.reduced);
    const walks = [...this.actors.values()].filter((a) => a.walk && a.trail).map((a) => ({ pts: a.walk!.pts, d: a.walk!.d, color: new THREE.Color(a.hue).lerp(new THREE.Color('#ffffff'), 0.35) }));
    this.fx.trails(walks, this.t, this.opts.reduced);
    this.world.life(dt, this.t, this.opts.reduced);
    this.paint(room);
    if (this.camAnim) {
      const c = this.camAnim;
      c.u = Math.min(1, c.u + dt / c.dur);
      const e = c.u < 0.5 ? 4 * c.u ** 3 : 1 - (-2 * c.u + 2) ** 3 / 2;
      this.camera.position.lerpVectors(c.p0, c.p1, e);
      this.controls.target.lerpVectors(c.t0, c.t1, e);
      if (c.u >= 1) this.camAnim = null;
    }
    this.controls.update();
  }

  private paint(room: Room) {
    const total = needsYouTotal(room);
    if (total !== this.boardCount) {
      this.boardCount = total;
      this.kit.T.drawBoard(total);
    }
    const byLot = new Map<number, LotState>();
    for (const m of room.mates) {
      const lead = this.actors.get(m.handle);
      const screens = new Map<number, 'busy' | 'idle'>();
      const atDesk = lead?.place === 'seat' && !lead.carried;
      screens.set(-1, m.status === 'busy' && atDesk ? 'busy' : 'idle');
      for (const h of m.helpers) if (this.actors.get(h.handle)?.place === 'seat') screens.set(h.seat, h.status === 'busy' ? 'busy' : 'idle');
      byLot.set(this.lotOf(m), { hue: m.hue, helpers: m.helpers.length, screens });
    }
    this.world!.paint((lot) => byLot.get(lot) ?? null);
  }

  private stepWalk(a: Actor, dt: number) {
    const w = a.walk!;
    w.v = walkSpeed(w.v, dt, w.len - w.d, a.isLead ? 4.6 : 4.2);
    w.d = Math.min(w.len, w.d + w.v * dt);
    const p = pathPoint(w.pts, w.d);
    a.pos = { x: p.x, z: p.z };
    let dr = p.dir - a.rot;
    dr = Math.atan2(Math.sin(dr), Math.cos(dr));
    a.rot += dr * (1 - Math.exp(-dt * 12));
    if (w.d >= w.len - 0.001) {
      a.walk = null;
      if (w.face !== undefined) a.rot = w.face;
      w.then?.();
    }
  }

  private poseOf(a: Actor): Pose {
    if (a.carried) return 'carry';
    if (a.walk) return 'walk';
    if (a.isYou) return 'type';
    if (a.place === 'visit') return 'talk';
    if (a.place === 'door') return 'wait';
    if (a.place === 'coffee') return 'coffee';
    if (a.waveUntil > this.t) return 'bye';
    const m = this.mate(a);
    if (!m) return 'lean';
    const now = this.opts.clock();
    if (a.isLead) return now - m.askedAt < 1500 ? 'wave' : poseOf(m.status, m.since, now);
    const h = m.helpers.find((x) => x.handle === a.handle);
    return h?.status === 'busy' ? 'type' : 'lean';
  }

  private animate(a: Actor, dt: number) {
    const reduced = this.opts.reduced;
    const pose = this.poseOf(a),
      k = ease(dt, 11, reduced),
      ph = this.t + a.phase,
      r = a.rig;
    const T = poseTargets(pose, ph, r.scale, reduced, a.walk?.d ?? 0);
    const kk = pose === 'walk' ? ease(dt, 30, reduced) : k;
    const j = (key: keyof Actor['j'], target: number, share: number) => (a.j[key] = follow(a.j[key], target, share));
    r.body.position.y = j('body', T.body, kk);
    r.torso.rotation.x = j('torsoX', T.torsoX, k);
    r.head.rotation.x = j('headX', T.headX, k);
    r.head.rotation.z = j('headZ', T.headZ, k);
    r.armL.rotation.x = j('aLx', T.aLx, kk);
    r.armL.rotation.z = j('aLz', T.aLz, k);
    r.armR.rotation.x = j('aRx', T.aRx, kk);
    r.armR.rotation.z = j('aRz', T.aRz, k);
    r.legL.t.rotation.x = j('lLt', T.lLt, kk);
    r.legR.t.rotation.x = j('lRt', T.lRt, kk);
    r.legL.k.rotation.x = j('lLk', T.lLk, kk);
    r.legR.k.rotation.x = j('lRk', T.lRk, kk);
    r.torso.scale.set(1, reduced ? 1 : 1 + Math.sin(ph * 1.6) * 0.012, 1);
    // seated characters sit into the chair; standing ones step beside it
    const so = j('standOff', T.standOff, k);
    const up = new THREE.Vector3(0, 1, 0);
    const side = new THREE.Vector3(0.5 * so, 0, 0.25 * so).applyAxisAngle(up, a.rot);
    const into = SEATED.has(pose) ? new THREE.Vector3(0, 0, 0.06).applyAxisAngle(up, a.rot) : new THREE.Vector3();
    const lift = j('lift', a.carried ? LIFT : 0, ease(dt, 14, reduced));
    a.drop = Math.max(0, a.drop - dt * 3.5);
    a.hop = Math.max(0, a.hop - dt * 3);
    const hopY = reduced ? 0 : Math.sin(a.hop * Math.PI) * 0.18;
    const squash = reduced ? 1 : 1 - Math.sin(a.drop * Math.PI) * 0.16;
    r.root.position.set(a.pos.x + side.x + into.x, lift + hopY, a.pos.z + side.z + into.z);
    // whoever is talked to turns toward the speaker, and the owner toward the door
    let turn = 0;
    const la = a.lookAt;
    if (la && !a.walk && !a.carried) {
      let d = Math.atan2(la.pos.x - a.pos.x, la.pos.z - a.pos.z) - a.rot;
      d = Math.atan2(Math.sin(d), Math.cos(d));
      turn = Math.max(-1.3, Math.min(1.3, d));
    }
    r.root.rotation.y = a.rot + j('turn', turn, ease(dt, 5, reduced));
    r.root.rotation.z = a.carried && !reduced ? Math.sin(ph * 7) * 0.16 : 0;
    r.eyes.scale.y = eyeOpen(pose, this.t, a.beat, reduced);
    const lead = a.isLead ? a.handle : a.lead;
    setOutline(r, this.selected === lead && a.isLead ? 'selected' : this.hovered === lead && a.isLead ? 'hover' : '');
    r.carryShadow.visible = lift > 0.05;
    if (r.carryShadow.visible) {
      const sc = 1.25 - lift * 0.12;
      r.carryShadow.position.set(0, (-lift - hopY + 0.04) / r.scale, 0);
      r.carryShadow.scale.set(sc, 1, sc);
    }
    r.root.scale.set(r.scale * (2 - squash), r.scale * squash, r.scale * (2 - squash));
    // a visitor's labels ride higher, so they don't cover the host's tag
    const ly = j('labelY', a.place === 'visit' ? 0.78 : 0.4, ease(dt, 8, reduced));
    for (const o of r.labels.objects) o.position.y = ly;
    this.label(a, pose);
    // fades: a reduced-motion move, an arrival, a departure
    if (a.fade) {
      a.fade.t += dt;
      if (a.fade.t >= FADE_HALF && !a.fade.done) {
        a.fade.done = true;
        a.fade.then();
      }
      a.opacity = fadeAt(a.fade.t);
      if (a.fade.t >= 2 * FADE_HALF) a.fade = null;
    }
    if (a.appear) {
      a.opacity = Math.min(1, a.opacity + dt / 0.35);
      if (a.opacity >= 1) a.appear = false;
    }
    if (a.vanish) a.opacity = Math.max(0, a.opacity - dt / 0.35);
    if (r.mat.opacity !== a.opacity) {
      r.mat.transparent = a.opacity < 1;
      r.mat.opacity = a.opacity;
      r.mat.needsUpdate = true;
    }
    r.root.visible = a.opacity > 0.01;
    r.labels.tag.style.opacity = r.labels.bubble.style.opacity = String(a.opacity);
  }

  private label(a: Actor, pose: Pose) {
    const L = a.rig.labels;
    if (a.isYou) return;
    const m = this.mate(a);
    const asks = (pose === 'wave' || pose === 'wait') && a.isLead;
    L.bang.classList.toggle('on', asks);
    L.bubble.classList.toggle('hi', asks);
    L.zzz.classList.toggle('on', pose === 'sleep');
    L.zzz.classList.toggle('still', this.opts.reduced);
    const bubble = a.bubbleUntil > this.t ? a.bubble : '';
    L.bubble.classList.toggle('on', !!bubble);
    if (bubble && a.shownBubble !== bubble) {
      a.shownBubble = bubble;
      L.bubble.innerHTML = `<div class="b">${esc(firstWords(bubble))}</div>`;
      a.bubW = a.bubH = 0;
    }
    let html = '';
    if (a.isLead && m) {
      const v = vendor(m.runtime);
      html = `<i class="dot ${esc(m.status)}"></i><b>${esc(m.handle)}</b>${v ? `<span class="v">${v}</span>` : ''}${m.needsYou ? `<span class="need">${m.needsYou}</span>` : ''}${m.action ? `<span class="act">${esc(m.action)}</span>` : ''}`;
    } else if (m) {
      const h = m.helpers.find((x) => x.handle === a.handle);
      html = `<b>${esc(h?.name ?? a.handle)}</b>${h?.item ? `<span class="item">${esc(h.item)}</span>` : ''}`;
    }
    if (html !== a.shownTag) {
      a.shownTag = html;
      L.tag.innerHTML = html;
      a.tagW = a.tagH = 0;
    }
    L.tag.classList.toggle('hover', this.hovered === a.handle);
    L.tag.classList.toggle('near', !a.isLead && (this.camDistance < HELPER_TAGS_WITHIN || this.hovered === a.lead || a.carried));
  }

  render() {
    this.renderer.render(this.scene, this.camera);
    this.labels.render(this.scene, this.camera);
    this.declutter();
  }

  /** Keeps name tags from covering each other. The tag that matters more (needs the owner, then live, then busy,
   *  then the nearer) keeps its place; another that would overlap is lifted just clear of it, with a leader line
   *  down to its owner. Zoomed out, idle and quiet roommates show no name unless they need the owner. */
  private declutter() {
    const el = this.renderer.domElement,
      w = el.clientWidth,
      h = el.clientHeight;
    if (!w || !h) return;
    const far = this.camDistance > NAMES_ALL_WITHIN && (this.room?.mates.length ?? 0) > NAMES_CROWD;
    const shown: { a: Actor; x: number; y: number; rank: number; talking: boolean }[] = [];
    const v = new THREE.Vector3();
    for (const a of [...this.actors.values(), ...(this.you ? [this.you] : [])]) {
      const L = a.rig.labels;
      const m = a.isLead ? this.mate(a) : undefined;
      const hushed = !!m && far && !m.needsYou && (m.status === 'idle' || m.status === 'quiet') && this.hovered !== a.handle && !a.carried && a.bubbleUntil <= this.t;
      L.tag.classList.toggle('hushed', hushed);
      const visible = a.isYou || (a.isLead ? !hushed : L.tag.classList.contains('near'));
      if (!visible || a.opacity < 0.05 || !a.rig.root.visible) continue;
      L.objects[0].getWorldPosition(v).project(this.camera);
      if (v.z > 1 || Math.abs(v.x) > 1.1 || Math.abs(v.y) > 1.1) continue;
      if (!a.tagW) {
        a.tagW = L.tag.offsetWidth;
        a.tagH = L.tag.offsetHeight;
      }
      const talking = a.bubbleUntil > this.t && L.bubble.classList.contains('on');
      if (talking && !a.bubW) {
        const b = L.bubble.firstElementChild as HTMLElement | null;
        a.bubW = b?.offsetWidth ?? 0;
        a.bubH = b?.offsetHeight ?? 0;
      }
      const rank = a.isYou || m?.needsYou ? 0 : m?.status === 'live' ? 1 : m?.status === 'busy' ? 2 : a.isLead ? 3 : 4;
      shown.push({ a, x: ((v.x + 1) / 2) * w, y: ((1 - v.y) / 2) * h, rank, talking });
    }
    // more important first; among equals the one lower on screen, nearer the camera, keeps its place
    shown.sort((p, q) => p.rank - q.rank || q.y - p.y || (p.a.handle < q.a.handle ? -1 : 1));
    const placed: Placed[] = [];
    for (const { a, x, y, talking } of shown) {
      // a speaking roommate's box takes in its bubble, which rides with the tag
      const half = Math.max(a.tagW, talking ? a.bubW : 0) / 2;
      const r = { x0: x - half, x1: x + half, y0: talking ? Math.min(y - a.tagH / 2, y - BUBBLE_RISE - a.bubH - BUBBLE_PAD) : y - a.tagH / 2, y1: y + a.tagH / 2 };
      let lift = 0;
      for (let tries = 0; tries < 8; tries++) {
        const hit = placed.find((o) => r.x0 < o.x1 && r.x1 > o.x0 && r.y0 - lift < o.y1 && r.y1 - lift > o.y0);
        if (!hit) break;
        lift = r.y1 - hit.y0 + TAG_GAP;
      }
      placed.push({ x0: r.x0, x1: r.x1, y0: r.y0 - lift, y1: r.y1 - lift });
      // a tag jumps clear at once and settles back gently, so two tags never cover each other even for a frame
      a.tagLift = this.opts.reduced || lift > a.tagLift ? lift : a.tagLift + (lift - a.tagLift) * 0.25;
      if (Math.abs(a.tagLift - lift) < 0.5) a.tagLift = lift;
      this.liftLabels(a, a.tagLift);
    }
    for (const a of this.actors.values()) if (a.tagLift && !shown.some((p) => p.a === a)) this.liftLabels(a, (a.tagLift = 0));
  }

  private liftLabels(a: Actor, lift: number) {
    const L = a.rig.labels,
      y = lift ? `0 ${-Math.round(lift)}px` : '';
    if (L.tag.style.translate === y) return;
    for (const e of [L.tag, L.bubble, L.bang, L.zzz]) e.style.translate = y;
    L.tag.style.setProperty('--lead', `${Math.round(lift)}px`);
    L.tag.classList.toggle('lifted', lift > 1);
  }

  /** Whether anything moves: the app can skip frames at rest under reduced motion. */
  get busy(): boolean {
    if (this.camAnim || this.carrying) return true;
    for (const a of this.actors.values()) if (a.walk || a.fade || a.appear || a.vanish || a.hop > 0 || a.drop > 0) return true;
    return this.fx.envelopes.length + this.fx.rings.length > 0;
  }

  /** A compact state line per character, for tests and the frozen-frame harness. */
  describe(): string[] {
    return [...this.actors.values()].map((a) => `${a.handle}:${a.place}${a.walk ? '/walk' : ''}:${this.poseOf(a)}@${a.pos.x.toFixed(1)},${a.pos.z.toFixed(1)}`);
  }

  dispose() {
    for (const a of [...this.actors.values()]) this.removeActor(a);
    if (this.you) this.removeActor(this.you);
    if (this.world) {
      this.scene.remove(this.world.group);
      this.world.dispose(this.scene);
    }
    this.fx.dispose();
    this.cache.dispose();
    disposeKit(this.kit);
    this.envMap.dispose();
    this.pmrem.dispose();
    this.controls.dispose();
    this.renderer.dispose();
    this.renderer.domElement.remove();
    this.labels.domElement.remove();
  }
}
