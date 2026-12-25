// Where labels go on screen so none covers another. Names win: a resident's tag is never moved, and a tag that
// lands on a more important one hides. Chips (a roadblock, a home's "!", a dark house's moon) move instead, to
// the nearest free spot, and keep a leader line to where they belong. When the anchor lies inside a label (a
// resident's "!" sits on its own name), the line stops at that label's edge; a spot is taken only if its line
// crosses no label, so a chip's line never runs through a name. Pure geometry, tested without a page.

export interface Box {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface Item {
  id: string;
  /** fixed: never moves or hides (districts, places); name: hides on a clash; chip: moves, with a leader. */
  kind: 'fixed' | 'name' | 'chip';
  rect: Box;
}

export interface Placement {
  dx: number;
  dy: number;
  hidden: boolean;
  /** Moved off its anchor: draw a line back to it. */
  led: boolean;
  /** The line, from the chip's centre: its length in pixels and its angle in radians. */
  lead: number;
  angle: number;
}

const GAP = 3;
/** How far a chip may move, in steps of its own size. */
const STEPS = 4;

const hits = (a: Box, b: Box, m = GAP) => a.left < b.right + m && a.right > b.left - m && a.top < b.bottom + m && a.bottom > b.top - m;
const shift = (r: Box, dx: number, dy: number): Box => ({ left: r.left + dx, right: r.right + dx, top: r.top + dy, bottom: r.bottom + dy });

/** Where the segment from (x0, y0) to (x1, y1) enters `r`, as a fraction of its length, or null if it misses. */
export function entry(x0: number, y0: number, x1: number, y1: number, r: Box): number | null {
  const dx = x1 - x0,
    dy = y1 - y0;
  let t0 = 0,
    t1 = 1;
  const edges: [number, number][] = [[-dx, x0 - r.left], [dx, r.right - x0], [-dy, y0 - r.top], [dy, r.bottom - y0]];
  for (const [p, q] of edges) {
    if (p === 0) {
      if (q < 0) return null;
      continue;
    }
    const t = q / p;
    if (p < 0) t0 = Math.max(t0, t);
    else t1 = Math.min(t1, t);
    if (t0 > t1) return null;
  }
  return t0;
}

/** Whether the segment from (x0, y0) to (x1, y1) passes through the inside of `r`. */
export function crosses(x0: number, y0: number, x1: number, y1: number, r: Box): boolean {
  return entry(x0, y0, x1, y1, inset(r, 1)) !== null;
}

const inset = (r: Box, m: number): Box => ({ left: r.left + m, right: r.right - m, top: r.top + m, bottom: r.bottom - m });
const inside = (x: number, y: number, r: Box) => x > r.left && x < r.right && y > r.top && y < r.bottom;
const STILL = { dx: 0, dy: 0, led: false, lead: 0, angle: 0 };

/** Places every item; items come in order of importance within their kind. */
export function declutter(items: Item[]): Map<string, Placement> {
  const out = new Map<string, Placement>();
  const labels: Box[] = [];
  const placed: Box[] = [];
  for (const it of items.filter((i) => i.kind === 'fixed')) {
    out.set(it.id, { ...STILL, hidden: false });
    labels.push(it.rect);
    placed.push(it.rect);
  }
  const names: Box[] = [];
  for (const it of items.filter((i) => i.kind === 'name')) {
    const hidden = names.some((n) => hits(it.rect, n, -2));
    out.set(it.id, { ...STILL, hidden });
    if (hidden) continue;
    names.push(it.rect);
    labels.push(it.rect);
    placed.push(it.rect);
  }
  for (const it of items.filter((i) => i.kind === 'chip')) {
    const r = it.rect,
      w = r.right - r.left,
      h = r.bottom - r.top;
    const ax = (r.left + r.right) / 2,
      ay = (r.top + r.bottom) / 2;
    const tries: [number, number][] = [[0, 0]];
    for (let s = 1; s <= STEPS; s++) tries.push([0, -s * (h + GAP * 2)], [0, s * (h + GAP * 2)], [s * (w / 2 + GAP * 2), 0], [-s * (w / 2 + GAP * 2), 0], [s * (w / 2 + GAP * 2), -s * (h + GAP * 2)], [-s * (w / 2 + GAP * 2), -s * (h + GAP * 2)]);
    // the label the chip belongs on, if its anchor is inside one: the line ends at its edge
    const home = labels.find((l) => inside(ax, ay, l));
    let done: Placement | null = null;
    for (const [dx, dy] of tries) {
      const at = shift(r, dx, dy);
      if (placed.some((p) => hits(at, p))) continue;
      if (!dx && !dy) {
        done = { ...STILL, hidden: false };
        placed.push(at);
        break;
      }
      const x0 = ax + dx,
        y0 = ay + dy;
      // a spot inside the home label would need no line, and the chip would cover the name
      if (home && inside(x0, y0, home)) continue;
      const t = home ? entry(x0, y0, ax, ay, home) ?? 1 : 1;
      const x1 = x0 + (ax - x0) * t,
        y1 = y0 + (ay - y0) * t;
      if (labels.some((l) => crosses(x0, y0, x1, y1, l))) continue;
      done = { dx, dy, hidden: false, led: true, lead: Math.hypot(x1 - x0, y1 - y0), angle: Math.atan2(y1 - y0, x1 - x0) };
      placed.push(at);
      break;
    }
    out.set(it.id, done ?? { ...STILL, hidden: true });
  }
  return out;
}
