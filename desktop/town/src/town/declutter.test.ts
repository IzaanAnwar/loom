import { describe, expect, it } from 'vitest';
import { crosses, declutter, type Box, type Item } from './declutter';

const box = (left: number, top: number, w: number, h: number): Box => ({ left, top, right: left + w, bottom: top + h });
const centre = (r: Box) => [(r.left + r.right) / 2, (r.top + r.bottom) / 2];

/** The drawn line of a placed chip, as a segment. */
function line(chip: Box, p: { dx: number; dy: number; lead: number; angle: number }) {
  const [cx, cy] = centre(chip);
  const x0 = cx + p.dx,
    y0 = cy + p.dy;
  return [x0, y0, x0 + Math.cos(p.angle) * p.lead, y0 + Math.sin(p.angle) * p.lead] as const;
}

describe('label placement', () => {
  it('finds a segment through a box and misses one beside it', () => {
    expect(crosses(0, 0, 100, 100, box(40, 40, 10, 10))).toBe(true);
    expect(crosses(0, 0, 100, 0, box(40, 10, 10, 10))).toBe(false);
  });

  it("stops a chip's line at its own resident's name instead of running through it", () => {
    // the waits-on-you "!" is anchored on Kai's head, inside Kai's tag
    const tag = box(100, 200, 90, 22),
      bang = box(130, 196, 26, 26);
    const p = declutter([
      { id: 'r:kai', kind: 'name', rect: tag },
      { id: 'b:kai', kind: 'chip', rect: bang },
    ]).get('b:kai')!;
    expect(p.hidden).toBe(false);
    expect(p.led).toBe(true);
    expect(p.lead).toBeGreaterThan(0);
    const moved = box(130 + p.dx, 196 + p.dy, 26, 26);
    expect(moved.bottom <= 200 || moved.top >= 222 || moved.right <= 100 || moved.left >= 190).toBe(true);
    const [x0, y0, x1, y1] = line(bang, p);
    expect(crosses(x0, y0, x1, y1, tag)).toBe(false);
    // and it still reaches the tag: its end is on the tag's edge
    expect(x1 >= 99 && x1 <= 191 && y1 >= 199 && y1 <= 223).toBe(true);
  });

  it("takes no spot whose line would cross another resident's name, even when the spot is free", () => {
    const names = [box(60, 100, 60, 20), box(160, 100, 60, 20), box(110, 60, 60, 20), box(100, 126, 80, 12)];
    // the chip overlaps the left name, so it must move
    const chip = box(110, 100, 26, 20);
    const items: Item[] = [...names.map((r, i) => ({ id: `r:${i}`, kind: 'name' as const, rect: r })), { id: 'k:x', kind: 'chip', rect: chip }];
    const p = declutter(items).get('k:x')!;
    expect(p.hidden || p.led).toBe(true);
    if (!p.hidden) {
      const [x0, y0, x1, y1] = line(chip, p);
      for (const r of names) expect(crosses(x0, y0, x1, y1, r)).toBe(false);
    }
  });

  it('keeps the more important of two clashing names and hides the other', () => {
    const p = declutter([
      { id: 'r:first', kind: 'name', rect: box(0, 0, 80, 20) },
      { id: 'r:second', kind: 'name', rect: box(10, 5, 80, 20) },
    ]);
    expect(p.get('r:first')!.hidden).toBe(false);
    expect(p.get('r:second')!.hidden).toBe(true);
  });

  it('never moves or hides a fixed label, and leaves a chip with room where it is', () => {
    const p = declutter([
      { id: 'd:loom', kind: 'fixed', rect: box(0, 0, 100, 30) },
      { id: 'k:ci', kind: 'chip', rect: box(10, 10, 30, 20) },
      { id: 'k:free', kind: 'chip', rect: box(300, 300, 30, 20) },
    ]);
    expect(p.get('d:loom')).toMatchObject({ dx: 0, dy: 0, hidden: false, led: false });
    expect(p.get('k:ci')!.led || p.get('k:ci')!.hidden).toBe(true);
    expect(p.get('k:free')).toMatchObject({ dx: 0, dy: 0, hidden: false, led: false });
  });
});
