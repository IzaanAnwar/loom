import { describe, expect, it } from 'vitest';
import { autoTier, pixelRatio, TIERS } from './pipeline';

const frames = (ms: number, n = 60) => Array.from({ length: n }, () => ms);

describe('quality tiers', () => {
  it('never draws above 1.5 device pixels a point, and a big window spends the same pixels as a laptop', () => {
    expect(pixelRatio(2, TIERS.high, 1280, 800)).toBe(1.5);
    expect(pixelRatio(2, TIERS.low, 1280, 800)).toBe(1);
    // a full-screen 5K-class window: the pixel budget lowers the ratio
    const big = pixelRatio(2, TIERS.balanced, 2560, 1440);
    expect(big).toBeLessThan(1);
    expect(big * big * 2560 * 1440).toBeLessThanOrEqual(TIERS.balanced.maxPx + 1);
    expect(pixelRatio(2, TIERS.balanced, 8000, 8000)).toBe(0.75);
  });

  it('the Low tier has no shadow map and only High blooms', () => {
    expect(TIERS.low.shadow).toBe(0);
    expect(Object.values(TIERS).filter((t) => t.bloom).map((t) => t.name)).toEqual(['High']);
  });

  it('picks from the opening frames: Low when slow, High only with room to spare and never on battery', () => {
    expect(autoTier(frames(16.6))).toBe('high');
    expect(autoTier(frames(16.6), { onBattery: true })).toBe('balanced');
    expect(autoTier(frames(20))).toBe('balanced');
    expect(autoTier(frames(30))).toBe('low');
    expect(autoTier([...frames(16.6, 50), ...frames(45, 10)])).toBe('low');
    expect(autoTier(frames(16.6), { lowPower: true })).toBe('low');
    // too few frames to tell
    expect(autoTier(frames(30, 10))).toBe('balanced');
  });
});
