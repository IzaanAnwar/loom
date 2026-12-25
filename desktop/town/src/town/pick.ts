// Picking on the CPU: a hash of 4 m cells over what can be clicked (residents, homes, places), so a pointer
// move costs one cell lookup, never a raycast over the whole town.
export const CELL_M = 4;

export interface Pickable {
  key: string;
  x: number;
  z: number;
  /** Its radius on the ground, in metres. */
  r: number;
  /** Ties go to the higher. */
  rank: number;
}

export class PickGrid {
  private cells = new Map<string, Pickable[]>();

  constructor(items: Iterable<Pickable>) {
    for (const p of items) {
      const c0 = Math.floor((p.x - p.r) / CELL_M),
        c1 = Math.floor((p.x + p.r) / CELL_M),
        r0 = Math.floor((p.z - p.r) / CELL_M),
        r1 = Math.floor((p.z + p.r) / CELL_M);
      for (let c = c0; c <= c1; c++)
        for (let r = r0; r <= r1; r++) {
          const k = `${c},${r}`;
          const list = this.cells.get(k);
          if (list) list.push(p);
          else this.cells.set(k, [p]);
        }
    }
  }

  /** What is under the ground point (x, z): the highest rank, then the nearest centre. */
  at(x: number, z: number): Pickable | null {
    const list = this.cells.get(`${Math.floor(x / CELL_M)},${Math.floor(z / CELL_M)}`);
    let best: Pickable | null = null,
      bestD = Infinity;
    for (const p of list ?? []) {
      const d = Math.hypot(p.x - x, p.z - z);
      if (d > p.r) continue;
      if (!best || p.rank > best.rank || (p.rank === best.rank && d < bestD)) [best, bestD] = [p, d];
    }
    return best;
  }
}
