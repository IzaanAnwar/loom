// Paces reads of loom's room: the app's wake asks for one, wakes that come faster share it, and a quiet room is
// read once in a while as a safety net. One read at a time, at most two a second, and none while hidden.

/** Two reads start at least this far apart. */
export const MIN_GAP_MS = 500;
/** A quiet room is read this often while it shows, in case a wake was missed. */
export const SAFETY_MS = 30_000;

export class ReadPacer {
  /** Reads started, for tests. */
  reads = 0;
  private busy = false;
  private wanted = false;
  private hidden = false;
  private stopped = true;
  private lastStart = -Infinity;
  private gapTimer: ReturnType<typeof setTimeout> | undefined;
  private safetyTimer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private readonly read: () => Promise<unknown>,
    private readonly gapMs = MIN_GAP_MS,
    private readonly safetyMs = SAFETY_MS,
  ) {}

  /** Starts the safety timer; reads come from wakes. */
  start() {
    this.stopped = false;
    this.armSafety();
  }

  /** The room may have changed: read soon. */
  wake() {
    if (this.stopped) return;
    this.wanted = true;
    this.pump();
  }

  /** Hidden, nothing is read; shown again, the room is read at once. */
  setHidden(hidden: boolean) {
    if (hidden === this.hidden) return;
    this.hidden = hidden;
    if (!hidden) return this.wake();
    this.wanted = false;
    this.clearTimers();
  }

  stop() {
    this.stopped = true;
    this.wanted = false;
    this.clearTimers();
  }

  private pump() {
    if (!this.wanted || this.busy || this.gapTimer !== undefined || this.stopped || this.hidden) return;
    const wait = this.lastStart + this.gapMs - Date.now();
    if (wait > 0) {
      this.gapTimer = setTimeout(() => {
        this.gapTimer = undefined;
        this.pump();
      }, wait);
      return;
    }
    this.wanted = false;
    this.busy = true;
    this.lastStart = Date.now();
    this.reads++;
    this.armSafety();
    this.read()
      .catch(() => {})
      .finally(() => {
        this.busy = false;
        this.pump();
      });
  }

  private armSafety() {
    clearTimeout(this.safetyTimer);
    this.safetyTimer = this.stopped || this.hidden ? undefined : setTimeout(() => this.wake(), this.safetyMs);
  }

  private clearTimers() {
    clearTimeout(this.gapTimer);
    clearTimeout(this.safetyTimer);
    this.gapTimer = this.safetyTimer = undefined;
  }
}

/** Keeps a pacer in step with the page's visibility; returns the unbind. */
export function followVisibility(pacer: ReadPacer, doc: Document = document): () => void {
  const on = () => pacer.setHidden(doc.visibilityState === 'hidden');
  doc.addEventListener('visibilitychange', on);
  on();
  return () => doc.removeEventListener('visibilitychange', on);
}
