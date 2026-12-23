// The office controller: reads the room through a transport, keeps the room model, feeds cues to the stage and
// runs the frame loop. The owner's drops pin desks through the same transport. The page around it gets one plain
// view object on every change.
import { dropHint, dropOn, hearsFirst, nearestPod, stepPod, type Arrow } from './drag';
import { lotAt, type Point } from './layout';
import { applyEvent, applyFeed, diff, fromSnapshot, mateOf, moveDesk, type Cue, type Room } from './roster';
import { Stage } from './stage';
import { explain, type RoomTransport } from './transport';
import type { Presence, RoomEvent } from './types';

/** The feed is read this often when nothing woke it. */
const POLL_MS = 2_000;
/** Wake-ups within this window are one read. */
const WAKE_MS = 150;
/** A roster change re-reads the snapshot after this pause, so a burst of events is one read. */
const RELOAD_MS = 300;
/** A drag holds loom's own desk moves this long; the hold is renewed while it lasts, up to CARRY_MAX_MS. */
const HOLD_SECS = 60;
const CARRY_MAX_MS = 10 * 60_000;
/** A keyboard pick-up with no key pressed for this long is put back. */
const KEY_CARRY_IDLE_MS = 30_000;
/** The snapshot is read again this often, so counts and actions loom changed off the feed show. */
const SNAPSHOT_MS = 30_000;
/** At rest (nothing walking, no camera move, no drag) the ambient loops are drawn this often. */
const REST_FRAME_MS = 1000 / 15;
/** Under reduced motion a still room is drawn this often (labels, the clock). */
const STILL_FRAME_MS = 500;
const MAX_DT = 0.05;
const FEED_PAGE = 500;
/** What the office says when the app's loom has no room map yet. */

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
  private raf = 0;
  private last = 0;
  private lastDrawn = 0;
  private poll = 0;
  private wakeTimer = 0;
  private reloadTimer = 0;
  private holdTimer = 0;
  private keyTimer = 0;
  private snapTimer = 0;
  private carriedAt = 0;
  private dirty = true;
  private hidden = false;
  private readonly onVisibility = () => this.setHidden(document.visibilityState === 'hidden');
  /** Frames drawn, for tests. */
  drawn = 0;
  private reading = false;
  private again = false;
  private unsubscribe: () => void = () => {};
  private carry: { who: string; lot: number } | null = null;
  private frames = 0;
  private frameTime = 0;
  private worst = 0;
  private showStats = false;
  private closed = false;

  constructor(
    readonly host: HTMLElement,
    private readonly opts: OfficeOptions,
  ) {
    this.stage = new Stage(host, { reduced: opts.reduced, night: opts.night, hour: this.hour(), clock: () => this.clock(), capture: opts.capture });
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
    if (this.opts.frozenAt !== undefined) return this.freeze(this.opts.frozenAt);
    this.stage.intro();
    this.unsubscribe = this.opts.transport.subscribe(() => this.wake());
    this.stage.onChange = () => this.invalidate();
    document.addEventListener('visibilitychange', this.onVisibility);
    this.run();
    this.host.dataset.ready = 'true';
  }

  /** Reading and drawing go on while the page is shown, and stop while it is hidden. */
  private run() {
    if (this.closed || this.hidden) return;
    this.poll = window.setInterval(() => void this.read(), POLL_MS);
    if (!this.opts.player) this.snapTimer = window.setInterval(() => this.reload(), SNAPSHOT_MS);
    this.last = performance.now();
    this.dirty = true;
    this.raf = requestAnimationFrame((t) => this.frame(t));
  }

  private pause() {
    cancelAnimationFrame(this.raf);
    clearInterval(this.poll);
    clearInterval(this.snapTimer);
    clearTimeout(this.reloadTimer);
    clearTimeout(this.wakeTimer);
  }

  setHidden(hidden: boolean) {
    if (hidden === this.hidden || this.opts.frozenAt !== undefined) return;
    this.hidden = hidden;
    if (hidden) return this.pause();
    this.run();
    // what happened while hidden is read at once
    void this.read();
    this.reload();
  }

  /** Something on screen changed: the next frame draws. */
  invalidate() {
    this.dirty = true;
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
    const before = this.room;
    const next = fromSnapshot(snap, this.clock(), before ?? undefined);
    if (before) next.seq = Math.max(next.seq, before.seq);
    this.room = next;
    this.stage.setRoom(next);
    if (before) this.stage.cue(diff(before, next).filter((c) => c.kind === 'desk' || c.kind === 'status'));
    this.invalidate();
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

  private wake() {
    clearTimeout(this.wakeTimer);
    this.wakeTimer = window.setTimeout(() => void this.read(), WAKE_MS);
  }

  /** Reads the feed from the room's seq, page after page, and acts it out. */
  private async read() {
    if (!this.room || this.opts.player || this.hidden) return;
    if (this.reading) {
      this.again = true;
      return;
    }
    this.reading = true;
    try {
      for (;;) {
        const feed = await this.opts.transport.events(this.room.seq, FEED_PAGE);
        if (this.closed) return;
        this.play(applyFeed(this.room, feed, this.clock()));
        const more = feed.events.length >= FEED_PAGE || this.again;
        this.again = false;
        if (!more || feed.reset) break;
      }
      if (this.view.error) this.emit({ error: null });
    } catch (e) {
      this.fail(e);
    } finally {
      this.reading = false;
    }
  }

  private play(cues: Cue[]) {
    if (!cues.length) return;
    this.stage.cue(cues);
    if (cues.some((c) => c.kind === 'reload')) this.reload();
    this.invalidate();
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

  private frame(t: number) {
    if (this.closed) return;
    const dt = Math.min(MAX_DT, Math.max(0, (t - this.last) / 1000));
    this.last = t;
    const t0 = performance.now();
    this.replay(dt);
    this.stage.step(dt);
    // at rest the room is drawn on change and its ambient loops at a low rate; under reduced motion it is still
    const every = this.opts.reduced ? STILL_FRAME_MS : REST_FRAME_MS;
    const rest = !this.dirty && !this.stage.busy && !this.carry && t - this.lastDrawn < every;
    if (!rest) {
      this.stage.render();
      this.lastDrawn = t;
      this.dirty = false;
      this.drawn++;
    }
    this.measure(dt, performance.now() - t0);
    this.raf = requestAnimationFrame((n) => this.frame(n));
  }

  private measure(dt: number, ms: number) {
    this.frames++;
    this.frameTime += dt;
    this.worst = Math.max(this.worst, ms);
    if (this.frameTime < 1) return;
    const stats: OfficeStats = { fps: Math.round(this.frames / this.frameTime), worst: Math.round(this.worst * 10) / 10, calls: this.stage.calls, characters: this.stage.characters };
    (window as unknown as { __officeStats?: OfficeStats }).__officeStats = stats;
    if (this.showStats) this.emit({ stats });
    this.frames = 0;
    this.frameTime = 0;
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
    const still = () => {
      if (this.closed) return;
      this.stage.render();
      this.raf = requestAnimationFrame(still);
    };
    still();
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
  }

  fit() {
    this.stage.fit(true);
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
    this.stage.beginCarry(who);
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
      this.emit({ hint: null });
      return;
    }
    const before = hearsFirst(room, c.who, null)[0];
    const fromDesk = { ...mateOf(room, c.who)!.desk };
    moveDesk(room, c.who, plan.to);
    this.stage.endCarry({ who: c.who, swap: plan.swap, fromDesk });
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
    this.pause();
    document.removeEventListener('visibilitychange', this.onVisibility);
    clearTimeout(this.keyTimer);
    clearTimeout(this.wakeTimer);
    clearTimeout(this.reloadTimer);
    clearTimeout(this.holdTimer);
    this.unsubscribe();
    this.stage.dispose();
  }
}
