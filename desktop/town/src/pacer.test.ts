import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { MIN_GAP_MS, ReadPacer, SAFETY_MS } from './pacer';

/** A read that stays in flight until `finish` is called. */
function slowReads() {
  const done: (() => void)[] = [];
  const read = vi.fn(() => new Promise<void>((resolve) => done.push(resolve)));
  const finish = async () => {
    done.shift()?.();
    await vi.advanceTimersByTimeAsync(0);
  };
  return { read, finish };
}

describe('the read pacer', () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(0);
  });
  afterEach(() => vi.useRealTimers());

  it('reads at once on a wake and folds a burst of wakes into one more read', async () => {
    const { read, finish } = slowReads();
    const p = new ReadPacer(read);
    p.start();
    p.wake();
    expect(read).toHaveBeenCalledTimes(1);
    for (let i = 0; i < 10; i++) p.wake();
    expect(read).toHaveBeenCalledTimes(1);
    await finish();
    await vi.advanceTimersByTimeAsync(MIN_GAP_MS);
    expect(read).toHaveBeenCalledTimes(2);
    await finish();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(read).toHaveBeenCalledTimes(2);
    p.stop();
  });

  it('keeps one read in flight at a time', async () => {
    const { read, finish } = slowReads();
    const p = new ReadPacer(read);
    p.start();
    p.wake();
    await vi.advanceTimersByTimeAsync(2_000);
    p.wake();
    await vi.advanceTimersByTimeAsync(2_000);
    expect(read).toHaveBeenCalledTimes(1);
    await finish();
    expect(read).toHaveBeenCalledTimes(2);
    p.stop();
  });

  it('reads at most twice a second however often it is woken', async () => {
    const read = vi.fn(() => Promise.resolve());
    const p = new ReadPacer(read);
    p.start();
    for (let t = 0; t < 10_000; t += 20) {
      p.wake();
      await vi.advanceTimersByTimeAsync(20);
    }
    expect(read.mock.calls.length).toBeLessThanOrEqual(21);
    expect(read.mock.calls.length).toBeGreaterThanOrEqual(19);
    p.stop();
  });

  it('reads a quiet room once every 30 s', async () => {
    const read = vi.fn(() => Promise.resolve());
    const p = new ReadPacer(read);
    p.start();
    await vi.advanceTimersByTimeAsync(SAFETY_MS - 1);
    expect(read).toHaveBeenCalledTimes(0);
    await vi.advanceTimersByTimeAsync(1);
    expect(read).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(2 * 60_000);
    expect(read).toHaveBeenCalledTimes(5);
    p.stop();
  });

  it('a wake puts the safety read off by another 30 s', async () => {
    const read = vi.fn(() => Promise.resolve());
    const p = new ReadPacer(read);
    p.start();
    await vi.advanceTimersByTimeAsync(20_000);
    p.wake();
    await vi.advanceTimersByTimeAsync(SAFETY_MS - 1);
    expect(read).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(read).toHaveBeenCalledTimes(2);
    p.stop();
  });

  it('reads nothing while hidden, and reads at once when shown', async () => {
    const read = vi.fn(() => Promise.resolve());
    const p = new ReadPacer(read);
    p.start();
    p.setHidden(true);
    p.wake();
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    expect(read).toHaveBeenCalledTimes(0);
    p.setHidden(false);
    expect(read).toHaveBeenCalledTimes(1);
    p.stop();
  });

  it('a wake waiting out the gap is dropped when the page hides', async () => {
    const read = vi.fn(() => Promise.resolve());
    const p = new ReadPacer(read);
    p.start();
    p.wake();
    await vi.advanceTimersByTimeAsync(0);
    p.wake();
    p.setHidden(true);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(read).toHaveBeenCalledTimes(1);
    p.stop();
  });

  it('reads nothing once stopped', async () => {
    const read = vi.fn(() => Promise.resolve());
    const p = new ReadPacer(read);
    p.start();
    p.stop();
    p.wake();
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    expect(read).toHaveBeenCalledTimes(0);
  });

  it('a failed read does not stop later ones', async () => {
    const read = vi.fn(() => Promise.reject(new Error('gone')));
    const p = new ReadPacer(read);
    p.start();
    p.wake();
    await vi.advanceTimersByTimeAsync(MIN_GAP_MS);
    p.wake();
    await vi.advanceTimersByTimeAsync(0);
    expect(read).toHaveBeenCalledTimes(2);
    p.stop();
  });
});
