import { describe, expect, it } from 'vitest';
import { FADE_HALF, ease, eyeOpen, fadeAt, follow, poseTargets, type Pose } from './motion';

// -0 and 0 are the same angle
const flat = (j: object) => Object.fromEntries(Object.entries(j).map(([k, v]) => [k, (v as number) + 0]));
const POSES: Pose[] = ['type', 'lean', 'sleep', 'wave', 'bye', 'wait', 'talk', 'coffee', 'walk', 'carry'];

describe('motion', () => {
  it('eases a share of the way each frame, and jumps under reduced motion', () => {
    const k = ease(1 / 60, 11, false);
    expect(k).toBeGreaterThan(0);
    expect(k).toBeLessThan(0.25);
    expect(ease(1 / 60, 11, true)).toBe(1);
    expect(follow(0, 1, ease(1 / 60, 11, true))).toBe(1);
  });

  it('a new target interrupts a move from where it is', () => {
    const k = ease(1 / 60, 11, false);
    const half = follow(follow(0, 1, k), 1, k);
    expect(follow(half, -1, k)).toBeLessThan(half);
  });

  it('every loop stops under reduced motion: the same pose at any phase', () => {
    for (const pose of POSES) {
      for (const ph of [1.75, 7.9]) expect(flat(poseTargets(pose, 0.3, 1.35, true, 2))).toEqual(flat(poseTargets(pose, ph, 1.35, true, 9)));
    }
  });

  it('typing and walking move with the phase otherwise', () => {
    expect(poseTargets('type', 0.3, 1.35, false)).not.toEqual(poseTargets('type', 0.5, 1.35, false));
    expect(poseTargets('walk', 0, 1.35, false, 0.2)).not.toEqual(poseTargets('walk', 0, 1.35, false, 0.6));
  });

  it('no blinking under reduced motion; asleep the eyes stay shut', () => {
    for (let t = 0; t < 20; t += 0.01) expect(eyeOpen('type', t, 1.4, true)).toBe(1);
    expect(eyeOpen('sleep', 3, 1.4, true)).toBeLessThan(0.5);
  });

  it('a reduced-motion move fades out, jumps and fades back in', () => {
    expect(fadeAt(0)).toBe(1);
    expect(fadeAt(FADE_HALF)).toBe(0);
    expect(fadeAt(2 * FADE_HALF)).toBe(1);
    expect(fadeAt(FADE_HALF * 0.5)).toBeCloseTo(0.5);
  });
});
