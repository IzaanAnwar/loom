import { describe, expect, it } from 'vitest';
import { ownerTown } from './fixture';
import { TownModel } from './model';
import { QUIET_W, arrange, lotsIn, streetW } from './place';

describe('the packed streets', () => {
  const town = ownerTown();
  const homes = (id: string) => town.residents.filter((r) => r.kind === 'session' && r.district === id).length;
  const spots = arrange(town.districts, homes);

  it('gives every repo a spot, one lot per home, and a quiet repo a small lawn with its tower', () => {
    expect(spots.size).toBe(9);
    for (const d of town.districts) expect(spots.get(d.id)!.lots).toBe(homes(d.id));
    expect(streetW(0)).toBe(QUIET_W);
  });

  it('never lets two streets overlap', () => {
    const boxes = [...spots.entries()].map(([id, s]) => ({ id, x0: s.x - streetW(s.lots) / 2, x1: s.x + streetW(s.lots) / 2, z: s.z }));
    for (const a of boxes) for (const b of boxes) if (a !== b && a.z === b.z) expect(a.x1 <= b.x0 || b.x1 <= a.x0, `${a.id} and ${b.id}`).toBe(true);
  });

  it('puts the busiest streets nearest the middle and the quiet ones at the edge', () => {
    const reach = (id: string) => Math.abs(spots.get(id)!.x);
    const busy = Math.max(...['pki-infra', 'loom'].map(reach));
    for (const quiet of ['landing', 'notifier', 'engineering', 'domains']) expect(reach(quiet)).toBeGreaterThan(busy);
  });

  it('keeps loom\'s order of homes along a street', () => {
    const m = new TownModel(ownerTown());
    const d = m.districts.get('pki-infra')!;
    expect(m.homesIn('pki-infra').map((r) => r.name)).toEqual(['Kai', 'Sora', 'Mika', 'Tomo']);
    expect(m.homesIn('pki-infra').map((r) => r.lot!.x)).toEqual(lotsIn(d).map((l) => l.x));
  });

  it('keeps every street in its place when a session starts or ends', () => {
    const count = new Map(town.districts.map((d) => [d.id, homes(d.id)]));
    const first = arrange(town.districts, (id) => count.get(id)!);
    const xs = (m: Map<string, { x: number }>) => Object.fromEntries([...m].map(([id, s]) => [id, s.x]));
    // a session starts in loom, then one ends in pki-infra, then a quiet repo gets its first home
    for (const [id, by] of [['loom', 1], ['pki-infra', -1], ['landing', 1]] as const) {
      const before = xs(first);
      count.set(id, count.get(id)! + by);
      const next = arrange(town.districts, (d) => count.get(d)!, first);
      const after = xs(next);
      for (const d of town.districts) if (d.id !== id) expect(after[d.id], `${d.id} after ${id} ${by > 0 ? 'gained' : 'lost'} a home`).toBe(before[d.id]);
      first.clear();
      for (const [k, v] of next) first.set(k, v);
    }
    // the street that changed still never overlaps another
    const boxes = [...first.entries()].map(([id, s]) => ({ id, x0: s.x - streetW(s.lots) / 2, x1: s.x + streetW(s.lots) / 2, z: s.z }));
    for (const a of boxes) for (const b of boxes) if (a !== b && a.z === b.z) expect(a.x1 <= b.x0 || b.x1 <= a.x0, `${a.id} and ${b.id}`).toBe(true);
  });
});
