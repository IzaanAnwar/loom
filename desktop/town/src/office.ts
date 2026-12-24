// The office controller: reads the room through a transport when the app wakes it, keeps the room model, feeds
// cues to the stage and draws on demand. The owner's drops pin desks through the same transport. The page around
// it gets one plain view object on every change.
import { dropHint, dropOn, hearsFirst, nearestPod, stepPod, type Arrow } from './drag';
import { Frames, type FrameKind } from './frames';
import type { LentGl } from './gl';
import { lotAt, type Point } from './layout';
import { ReadPacer } from './pacer';
import { applyEvent, applyFeed, diff, fromSnapshot, mateOf, moveDesk, nextWallChange, type Cue, type Room } from './roster';
import { Stage } from './stage';
import { explain, type RoomTransport } from './transport';
import type { Presence, RoomEvent } from './types';

/** A roster change re-reads the snapshot after this pause, so a burst of events is one read. */
const RELOAD_MS = 300;
/** A drag holds loom's own desk moves this long; the hold is renewed while it lasts, up to CARRY_MAX_MS. */
const HOLD_SECS = 60;
const CARRY_MAX_MS = 10 * 60_000;
/** A keyboard pick-up with no key pressed for this long is put back. */
const KEY_CARRY_IDLE_MS = 30_000;
const FEED_PAGE = 500;

/** One thing that happens in a played room: an event (seq and time are filled in) or a session's turn state. */
export interface Played {
  event?: Omit<RoomEvent, 'seq' | 'at'>;
  presence?: Omit<Presence, 'since'> & { since?: string };
}

/** A room that plays in stage time instead of reading loom's feed: what a test page shows for screenshots and the
 *  frame-rate check, the same frame every time. */
export interface Player {
  /** The room clock at stage time 0, in ms. */
  epoch: number;
  /** What happens in this frame, which ends at stage time `t` after `dt` seconds. */
  take(t: number, dt: number): Played[];
}

export interface OfficeStats {
  fps: number;
  worst: number;
  calls: number;
  characters: number;
}

export interface OfficeView {
  room: Room | null;
  selected: string | null;
  hint: string | null;
  /** A short line after a drop: what changed. */
  notice: string | null;
  error: string | null;
  stats: OfficeStats | null;
}

export interface OfficeOptions {
  transport: RoomTransport;
  reduced: boolean;
  night: boolean;
  /** The sun's hour in the light look; the local time by default. */
  hour?: number;
  /** A played room instead of loom's feed. */
  player?: Player;
  /** Freeze at this many stage seconds: the same frame every time, for screenshots. */
  frozenAt?: number;
  /** Keep drawn frames readable, for screenshots and pixel checks. */
  capture?: boolean;
  /** Draw with this renderer (the town's) instead of making one; it is handed back as it came. */
  gl?: LentGl;
  onView(view: OfficeView): void;
}

const localHour = () => {
  const d = new Date();
  return d.getHours() + d.getMinutes() / 60;
};

export class Office {
  readonly stage: Stage;
  private room: Room | null = null;
  private view: OfficeView = { room: null, selected: null, hint: null, notice: null, error: null, stats: null };
  readonly frames: Frames;
  private readonly pacer = new ReadPacer(() => this.read());
  private reloadTimer = 0;
  private holdTimer = 0;
  private keyTimer = 0;
  private carriedAt = 0;
  private hidden = false;
  private readonly onVisibility = () => this.setHidden(document.visibilityState === 'hidden');
  private unsubscribe: () => void = () => {};
  private carry: { who: string; lot: number } | null = null;
  private statsFrom = 0;
  private counted = 0;
  private worst = 0;
  private showStats = false;
  private closed = false;

  constructor(
    readonly host: HTMLElement,
    private readonly opts: OfficeOptions,
  ) {
    this.stage = new Stage(host, { reduced: opts.reduced, night: opts.night, hour: this.hour(), clock: () => this.clock(), capture: opts.capture, gl: opts.gl });
    // a frozen frame has no life to show: it draws on change only
    this.frames = new Frames(
      { moving: () => this.moving(), step: (dt) => this.step(dt), draw: (k) => this.draw(k), dueIn: () => this.dueIn(), rest: () => this.setLife(false) },
      opts.reduced || opts.frozenAt !== undefined,
    );
  }

  /** Frames drawn, for tests. */
  get drawn() {
    return this.frames.drawn;
  }

  /** Feed reads started, for tests. */
  get reads() {
    return this.pacer.reads;
  }

  private hour() {
    return this.opts.hour ?? localHour();
  }

  /** The room's clock in ms: real time live; a played room's epoch plus stage time. */
  clock(): number {
    return this.opts.player ? this.opts.player.epoch + this.stage.t * 1000 : Date.now();
  }

  async start() {
    this.stage.resize();
    try {
      await this.load();
    } catch (e) {
      this.fail(e);
    }
    if (this.closed) return;
    this.stage.onChange = () => this.invalidate();
    if (this.opts.frozenAt !== undefined) return this.freeze(this.opts.frozenAt);
    // a failed first read leaves no floor to fly over
    if (this.room) this.stage.intro();
    // the feed is read when the app says the room changed, never on a timer of its own but the safety read
    this.unsubscribe = this.opts.transport.subscribe(() => this.pacer.wake());
    document.addEventListener('visibilitychange', this.onVisibility);
    if (!this.opts.player) this.pacer.start();
    this.frames.start();
    this.setHidden(document.visibilityState === 'hidden');
    this.host.dataset.ready = 'true';
  }

  /** Hidden, nothing is read or drawn; shown again, the feed is read at once and one frame catches up. */
  setHidden(hidden: boolean) {
    if (hidden === this.hidden || this.opts.frozenAt !== undefined) return;
    this.hidden = hidden;
    this.frames.pause(hidden);
    this.pacer.setHidden(hidden);
    if (hidden) clearTimeout(this.reloadTimer);
  }

  /** Something on screen changed: one frame draws. */
  invalidate() {
    this.frames.invalidate();
  }

  /** Before a cue or a room change: a stage at rest steps over the time it stood still. */
  private changed() {
    this.frames.catchUp();
  }

  /** The page gets a copy: the room here is mutated in place, and a copy is what lets the page see a change. */
  private emit(patch: Partial<OfficeView> = {}) {
    this.view = { ...this.view, ...patch, room: this.room ? structuredClone(this.room) : null };
    this.opts.onView(this.view);
  }

  private fail(e: unknown) {
    this.emit({ error: explain(e) });
  }

  /** The first read, and every re-read after a roster change: what changed since the last read is acted out. */
  private async load() {
    const snap = await this.opts.transport.snapshot();
    if (this.closed) return;
    this.changed();
    const before = this.room;
    const next = fromSnapshot(snap, this.clock(), before ?? undefined);
    if (before) next.seq = Math.max(next.seq, before.seq);
    this.room = next;
    this.stage.setRoom(next);
    if (before) this.stage.cue(diff(before, next).filter((c) => c.kind === 'desk' || c.kind === 'status'));
    this.frames.settle();
    this.emit({ error: null });
  }

  private reload() {
    clearTimeout(this.reloadTimer);
    if (this.hidden) return;
    this.reloadTimer = window.setTimeout(() => {
      // a re-read waits for the drop, so the carried roommate is not moved under the pointer
      if (this.carry) return this.reload();
      this.load().catch((e) => this.fail(e));
    }, RELOAD_MS);
  }

  /** Reads the feed from the room's seq, page after page, and acts it out. The pacer runs one at a time. */
  private async read() {
    if (!this.room || this.opts.player || this.hidden) return;
    try {
      for (;;) {
        const feed = await this.opts.transport.events(this.room.seq, FEED_PAGE);
        if (this.closed) return;
        this.play(applyFeed(this.room, feed, this.clock()));
        if (feed.events.length < FEED_PAGE || feed.reset) break;
      }
      if (this.view.error) this.emit({ error: null });
    } catch (e) {
      this.fail(e);
    }
  }

  private play(cues: Cue[]) {
    if (!cues.length) return;
    this.changed();
    this.stage.cue(cues);
    if (cues.some((c) => c.kind === 'reload')) this.reload();
    this.frames.settle();
    this.emit();
  }

  /** A played room's events up to the stage's time. */
  private replay(dt: number) {
    const player = this.opts.player;
    if (!player || !this.room) return;
    const now = this.clock();
    for (const s of player.take(this.stage.t, dt)) this.apply(s, now);
  }

  private apply(s: Played, now: number) {
    const room = this.room!;
    if (s.event) {
      room.seq++;
      const cues = applyEvent(room, { ...s.event, seq: room.seq, at: new Date(now).toISOString() }, now);
      this.play(cues.filter((c) => c.kind !== 'reload'));
    }
    if (s.presence) this.play(applyFeed(room, { events: [], next_seq: room.seq, presence: [s.presence] }, now));
  }

  /** Whether something moves: a walk, a fade, a camera flight, a carry, or a played room's clock. */
  private moving(): boolean {
    return !!this.opts.player || this.stage.busy || !!this.carry;
  }

  private step(dt: number) {
    if (this.opts.frozenAt !== undefined || this.closed) return;
    this.replay(dt);
    this.stage.step(dt);
  }

  private draw(kind: FrameKind) {
    if (this.closed) return;
    const t0 = performance.now();
    this.stage.render();
    if (kind !== 'change') this.setLife(true);
    this.measure(performance.now() - t0);
  }

  /** The labels' CSS loops (a raised hand, Zzz) run while frames do and stop at rest. */
  private setLife(on: boolean) {
    this.host.dataset.life = on ? 'on' : 'off';
  }

  /** Ms until the room changes by the clock alone. */
  private dueIn(): number {
    if (!this.room || this.opts.frozenAt !== undefined) return Infinity;
    const now = this.clock();
    return Math.min(this.stage.dueIn() * 1000, nextWallChange(this.room, now) - now);
  }

  /** Drawn frames a second and the worst frame's cost, over each second that draws. */
  private measure(ms: number) {
    const now = performance.now();
    if (!this.statsFrom) this.statsFrom = now;
    this.counted++;
    this.worst = Math.max(this.worst, ms);
    const secs = (now - this.statsFrom) / 1000;
    if (secs < 1) return;
    const stats: OfficeStats = { fps: Math.round(this.counted / secs), worst: Math.round(this.worst * 10) / 10, calls: this.stage.calls, characters: this.stage.characters };
    (window as unknown as { __officeStats?: OfficeStats }).__officeStats = stats;
    if (this.showStats) this.emit({ stats });
    this.statsFrom = now;
    this.counted = 0;
    this.worst = 0;
  }

  /** Acts out one event or turn state now, as the feed would: a test page drives a room with it. */
  inject(s: Played) {
    if (this.room) this.apply(s, this.clock());
  }

  /** The stage, for tests that read the renderer's counters. */
  get stageForTests() {
    return this.stage;
  }

  /** Steps the same simulation to `at` seconds, then keeps showing that frame. */
  private freeze(at: number) {
    while (this.stage.t < at - 1e-9) {
      this.replay(1 / 60);
      this.stage.step(1 / 60);
    }
    this.stage.step(0);
    this.frames.start();
    this.host.dataset.ready = 'true';
  }

  // ---- what the page asks for ----

  toggleStats() {
    this.showStats = !this.showStats;
    this.emit({ stats: null });
  }

  setTheme(night: boolean) {
    this.opts.night = night;
    this.stage.setTheme(night, this.hour());
    this.invalidate();
  }

  setReduced(reduced: boolean) {
    this.opts.reduced = reduced;
    this.stage.opts.reduced = reduced;
    this.frames.reduced = reduced || this.opts.frozenAt !== undefined;
    this.invalidate();
  }

  fit() {
    this.stage.fit(true);
    this.invalidate();
  }

  select(handle: string | null) {
    const lead = handle ? this.stage.leadHandle(handle) : null;
    this.stage.selected = lead;
    this.invalidate();
    this.emit({ selected: lead });
  }

  hover(handle: string | null) {
    this.stage.hovered = handle ? this.stage.leadHandle(handle) : null;
    this.invalidate();
  }

  focus(handle: string) {
    this.stage.focus(this.stage.leadHandle(handle));
    this.invalidate();
  }

  /** Who `handle` hears first, nearest desk first. */
  hearing(handle: string): string[] {
    return this.room ? hearsFirst(this.room, handle, null) : [];
  }

  /** The floor and its pods, for the list view's keyboard moves. */
  get plan() {
    return { floor: this.stage.floor, pods: this.stage.pods };
  }

  // ---- carrying a roommate ----

  get carrying() {
    return this.carry?.who ?? null;
  }

  /** Picks a roommate up; its helpers follow when it lands. Loom holds its own desk moves meanwhile. */
  pickUp(handle: string): boolean {
    const who = this.stage.leadHandle(handle);
    const m = this.room ? mateOf(this.room, who) : undefined;
    if (!m || this.carry || !this.stage.canCarry(who)) return false;
    this.carry = { who, lot: lotAt(this.stage.floor, m.desk) };
    this.carriedAt = Date.now();
    this.changed();
    this.stage.beginCarry(who);
    this.invalidate();
    this.aimAt(this.carry.lot);
    this.hold();
    return true;
  }

  private hold() {
    clearTimeout(this.holdTimer);
    if (!this.carry) return;
    // loom's placement is held for at most ten minutes, however long a drag lasts
    if (Date.now() - this.carriedAt >= CARRY_MAX_MS) return this.cancel();
    this.opts.transport.hold(HOLD_SECS).catch(() => {});
    this.holdTimer = window.setTimeout(() => this.hold(), (HOLD_SECS - 5) * 1000);
  }

  private aimAt(lot: number) {
    if (!this.carry || !this.room) return;
    this.carry.lot = lot;
    const drop = dropOn(this.room, this.stage.floor, this.carry.who, lot);
    this.stage.aim(lot, hearsFirst(this.room, this.carry.who, drop));
    this.emit({ hint: dropHint(this.room, this.stage.floor, this.carry.who, lot) });
  }

  /** The carried roommate follows the pointer over the floor; the pod under it is the target. */
  carryOver(p: Point) {
    if (!this.carry) return;
    this.stage.carryOver(p);
    this.invalidate();
    const lot = nearestPod(this.stage.floor, this.stage.pods, p);
    if (lot >= 0 && lot !== this.carry.lot) this.aimAt(lot);
  }

  /** Keyboard carry: an arrow picks the selected roommate up, or moves its target to the next pod that way. */
  arrow(key: Arrow): boolean {
    const who = this.view.selected;
    if (!who) return false;
    if (!this.carry && !this.pickUp(who)) return false;
    clearTimeout(this.keyTimer);
    this.keyTimer = window.setTimeout(() => this.cancel(), KEY_CARRY_IDLE_MS);
    const next = stepPod(this.stage.floor, this.stage.pods, this.carry!.lot, key);
    const at = this.stage.floor.lots[next];
    this.stage.carryOver({ x: at.x + 0.9, z: at.z + 1.3 });
    this.aimAt(next);
    return true;
  }

  /** Lands the carried roommate on its target: pinned there, swapping with whoever sat there. */
  drop() {
    const c = this.carry;
    const room = this.room;
    if (!c || !room) return;
    this.carry = null;
    clearTimeout(this.holdTimer);
    clearTimeout(this.keyTimer);
    const plan = dropOn(room, this.stage.floor, c.who, c.lot);
    if (!plan) {
      this.stage.endCarry(null);
      this.frames.settle();
      this.emit({ hint: null });
      return;
    }
    const before = hearsFirst(room, c.who, null)[0];
    const fromDesk = { ...mateOf(room, c.who)!.desk };
    moveDesk(room, c.who, plan.to);
    this.stage.endCarry({ who: c.who, swap: plan.swap, fromDesk });
    this.frames.settle();
    const after = hearsFirst(room, c.who, null);
    const then = after[1] ? `, then ${after[1]}` : '';
    const was = before && before !== after[0] ? ` (was ${before})` : '';
    this.emit({ hint: null, notice: after.length ? `${c.who} is pinned here and now hears ${after[0]} first${then}${was}.` : `${c.who} is pinned here.` });
    this.opts.transport
      .pin(c.who, plan.to.x, plan.to.z)
      .then((res) => this.play(moveDesk(room, res.handle, res.desk, res.swapped)))
      .catch((e) => {
        this.fail(e);
        this.reload();
      });
  }

  /** Moves a roommate's desk to `lot` without carrying it (the list view's keyboard move): it walks there. */
  pinTo(who: string, lot: number) {
    const room = this.room;
    const plan = room ? dropOn(room, this.stage.floor, who, lot) : null;
    if (!room || !plan) return;
    this.play(moveDesk(room, who, plan.to));
    this.emit({ notice: `${who} is pinned at its new desk.` });
    this.opts.transport
      .pin(who, plan.to.x, plan.to.z)
      .then((res) => this.play(moveDesk(room, res.handle, res.desk, res.swapped)))
      .catch((e) => {
        this.fail(e);
        this.reload();
      });
  }

  /** Puts the carried roommate back where it was. */
  cancel() {
    if (!this.carry) return;
    this.carry = null;
    clearTimeout(this.holdTimer);
    clearTimeout(this.keyTimer);
    this.stage.endCarry(null);
    this.frames.settle();
    this.emit({ hint: null });
  }

  /** "Let loom place it": the pin goes; loom may move the desk later. */
  async letLoomPlace(handle: string) {
    try {
      const desk = await this.opts.transport.unpin(handle);
      const m = this.room ? mateOf(this.room, handle) : undefined;
      if (m) m.desk = { ...m.desk, pinned: desk.pinned };
      this.emit({ notice: `Loom places ${handle}'s desk from now on.` });
    } catch (e) {
      this.fail(e);
    }
  }

  dismissNotice() {
    this.emit({ notice: null });
  }

  destroy() {
    this.closed = true;
    this.frames.stop();
    this.pacer.stop();
    document.removeEventListener('visibilitychange', this.onVisibility);
    clearTimeout(this.keyTimer);
    clearTimeout(this.reloadTimer);
    clearTimeout(this.holdTimer);
    this.unsubscribe();
    this.stage.dispose();
  }
}
