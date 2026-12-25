import { describe, expect, it } from 'vitest';
import { ISO_TIME } from './clock';
import { fixtureLaws, fixtureNeeds, fixturePlaque, smallTown } from './fixture';

// The screenshots are judged from this town, so it must agree with itself as loom's own answers do.
describe('the small town agrees with itself', () => {
  const t = smallTown();
  it('counts what its lists hold', () => {
    const needs = fixtureNeeds();
    expect(t.summary.need_you).toBe(needs.count);
    expect(t.summary.need_you).toBe(t.residents.reduce((a, r) => a + (r.needs_you ?? 0), 0));
    expect(t.summary.laws).toBe(fixtureLaws().filter((l) => !l.revoked_at).length);
    expect(t.summary.letters).toBe(t.letters.length);
    expect(t.residents.find((r) => r.id === 's-kaze')?.letters).toBe(t.letters.filter((l) => l.to === 's-kaze').length);
    expect(t.summary.plaques).toBe(t.plaques.length);
    expect(t.summary.yard).toBe(t.yard.filter((p) => p.state === 'open').length);
    for (const p of t.plaques) {
      const d = fixturePlaque(p.id)!;
      expect([d.merged.length, d.done.length]).toEqual([p.prs, p.items]);
    }
  });
  it('sends times as loom does, ISO', () => {
    for (const b of t.blocks) expect(b.since).toMatch(ISO_TIME);
    expect(t.summary.everyone?.at).toMatch(ISO_TIME);
    for (const l of fixtureLaws()) expect(l.made_at).toMatch(ISO_TIME);
  });
});
