import { describe, expect, it } from 'vitest';
import { spotsFor } from '../test/fixture';
import { DEFAULT_PITCH, floorOf, hearingOrder, lotAt, pathLength, podsOf, route, seatEnd } from './layout';

describe('the floor', () => {
  it("reads loom's grid: 6.6 m pitch, a lot per spot", () => {
    const f = floorOf(spotsFor(6));
    expect(f.pitch).toBeCloseTo(DEFAULT_PITCH);
    expect(f.lots).toHaveLength(9);
    expect(lotAt(f, { x: 6.6, z: 6.6 })).toBe(4);
    expect(lotAt(f, { x: 3.3, z: 3.3 })).toBe(-1);
  });

  it('pods are the taken lots, plus one spare while a roommate is carried', () => {
    const f = floorOf(spotsFor(6));
    expect([...podsOf(f, [0, 4])].sort()).toEqual([0, 4]);
    expect(podsOf(f, [0, 4], true).size).toBe(3);
  });

  it('walks follow the aisles, never through a desk', () => {
    const f = floorOf(spotsFor(6));
    const pts = route(f, seatEnd(f, 0, -1), seatEnd(f, 8, -1));
    for (let i = 1; i < pts.length; i++) {
      const a = pts[i - 1],
        b = pts[i];
      expect(Math.abs(a.x - b.x) < 1e-6 || Math.abs(a.z - b.z) < 1e-6).toBe(true);
    }
    expect(pathLength(pts)).toBeGreaterThan(2 * DEFAULT_PITCH);
  });

  it('hears nearest first, the stronger tie on equal distance, then the handle', () => {
    const desks = [
      { handle: 'A', at: { x: 0, z: 0 } },
      { handle: 'C', at: { x: 6.6, z: 0 } },
      { handle: 'B', at: { x: -6.6, z: 0.01 } },
      { handle: 'D', at: { x: 0, z: 13.2 } },
    ];
    expect(hearingOrder('A', desks[0].at, desks, () => 0)).toEqual(['B', 'C', 'D']);
    expect(hearingOrder('A', desks[0].at, desks, (_, b) => (b === 'C' ? 0.9 : 0))).toEqual(['C', 'B', 'D']);
  });
});
