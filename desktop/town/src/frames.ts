// When the office draws. Like the town it draws on demand, at three speeds: every display frame while something
// moves (a walk, a camera flight, a drag) and for a moment after a cue so poses ease in; gentle life (typing,
// breathing, steam) at 30 fps for 20 s after the last input while the window has focus; and nothing at all at
// rest, not even an animation frame. A change due later at rest (a bubble ends, a roommate dozes off) is a timer.

/** Gentle life runs at this rate. */
export const AMBIENT_MS = 1000 / 30;
/** Gentle life settles this long after the last input. */
export const ATTEND_MS = 20_000;
/** After a cue, frames run this long so poses and name tags ease into place. */
const SETTLE_MS = 1_000;
const MAX_DT = 0.05;
const INPUTS = ['pointermove', 'pointerdown', 'wheel', 'keydown'] as const;

/** What a drawn frame is for: something moving, gentle life, or one change. */
export type FrameKind = 'move' | 'life' | 'change';

export interface FrameHost {
  /** Something moves: frames run at the display's rate. */
  moving(): boolean;
  /** Advances the room by `dt` seconds. */
  step(dt: number): void;
  draw(kind: FrameKind): void;
  /** Ms until a timed change at rest, or Infinity. */
  dueIn(): number;
  /** The loop stopped: nothing draws until the next change. */
  rest(): void;
}

export class Frames {
  attendMs = ATTEND_MS;
  /** Frames drawn, for tests. */
  drawn = 0;
  private raf = 0;
  private timer = 0;
  private dirty = true;
  private paused = false;
  private running = false;
  /** The loop stopped: the next step covers the whole gap. */
  private resting = true;
  private lastStep = 0;
  private lastLife = 0;
  private settleUntil = 0;
  private attendUntil = 0;
  private focused = document.hasFocus?.() ?? true;

  constructor(
    private readonly host: FrameHost,
    public reduced: boolean,
  ) {}

  start() {
    if (this.running) return;
    this.running = true;
    for (const ev of INPUTS) window.addEventListener(ev, this.onInput, { passive: true });
    window.addEventListener('focus', this.onFocus);
    window.addEventListener('blur', this.onBlur);
    // stepping in is input
    this.attend();
    this.invalidate();
  }

  stop() {
    this.running = false;
    this.halt();
    for (const ev of INPUTS) window.removeEventListener(ev, this.onInput);
    window.removeEventListener('focus', this.onFocus);
    window.removeEventListener('blur', this.onBlur);
  }

  /** Hidden, nothing draws; shown again, one frame catches up. */
  pause(paused: boolean) {
    this.paused = paused;
    if (paused) this.halt();
    else this.invalidate();
  }

  /** Something on screen changed: one frame. */
  invalidate() {
    this.dirty = true;
    this.wake();
  }

  /** A cue: frames run a moment so poses ease in. Under reduced motion poses snap, so one frame is enough. */
  settle() {
    if (!this.reduced) this.settleUntil = performance.now() + SETTLE_MS;
    this.invalidate();
  }

  /** The owner is here: gentle life runs for the next 20 s. */
  attend() {
    this.attendUntil = performance.now() + this.attendMs;
    this.wake();
  }

  /** At rest the room's clock stands still: before a change, it steps over the gap at once. */
  catchUp() {
    if (!this.resting || !this.lastStep) return;
    const now = performance.now();
    this.host.step(Math.max(0, (now - this.lastStep) / 1000));
    this.lastStep = now;
    this.resting = false;
  }

  /** What draws now. */
  get mode(): 'rest' | 'life' | 'move' {
    const now = performance.now();
    if (this.host.moving() || now < this.settleUntil) return 'move';
    return this.lifeOn(now) ? 'life' : 'rest';
  }

  /** Whether a frame is asked for at all. */
  get waiting(): boolean {
    return this.raf !== 0;
  }

  private readonly onInput = () => this.attend();
  private readonly onFocus = () => {
    this.focused = true;
    this.attend();
  };
  private readonly onBlur = () => {
    this.focused = false;
  };

  private lifeOn(now: number) {
    return !this.reduced && this.focused && now < this.attendUntil;
  }

  private wants(now: number) {
    if (this.paused || !this.running || document.hidden) return false;
    return this.dirty || this.host.moving() || now < this.settleUntil || this.lifeOn(now);
  }

  private wake() {
    clearTimeout(this.timer);
    this.timer = 0;
    if (!this.raf && this.running && !this.paused) this.raf = requestAnimationFrame(this.onFrame);
  }

  private halt() {
    cancelAnimationFrame(this.raf);
    clearTimeout(this.timer);
    this.raf = this.timer = 0;
    this.resting = true;
  }

  private readonly onFrame = (now: number) => {
    this.raf = 0;
    this.tick(now);
    if (this.wants(performance.now())) return this.wake();
    this.resting = true;
    this.host.rest();
    const due = this.host.dueIn();
    if (Number.isFinite(due) && this.running && !this.paused) this.timer = window.setTimeout(() => this.invalidate(), Math.max(16, due));
  };

  /** One display frame: steps and draws only when something changed, moves, or gentle life is due. */
  private tick(now: number): boolean {
    const moving = this.host.moving() || now < this.settleUntil;
    // at 30 fps every other display frame is skipped; a 4 ms slack keeps a 60 Hz display from drifting to 20 fps
    const life = !moving && this.lifeOn(now) && now - this.lastLife >= AMBIENT_MS - 4;
    if (!this.dirty && !moving && !life) return false;
    let dt = this.lastStep ? Math.max(0, (now - this.lastStep) / 1000) : 0;
    if (!this.resting) dt = Math.min(MAX_DT, dt);
    this.resting = false;
    this.lastStep = now;
    if (life) this.lastLife = now;
    this.dirty = false;
    this.host.step(dt);
    this.host.draw(moving ? 'move' : life ? 'life' : 'change');
    this.drawn++;
    return true;
  }
}
