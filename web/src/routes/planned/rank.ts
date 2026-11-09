/** The rank writes that keep a dropped item where it landed: between its neighbours; with no ranked neighbour
 *  before it, the items above it get ranks too, so the order holds after the next read. */
export function rankWrites(items: { id: string; plan_rank?: number }[], movedId: string): [string, number][] {
  const i = items.findIndex((c) => c.id === movedId);
  const prev = items[i - 1];
  const next = items[i + 1];
  const writes: [string, number][] = [];
  if (!prev) writes.push([movedId, next?.plan_rank !== undefined ? next.plan_rank - 1 : 1]);
  else if (prev.plan_rank !== undefined)
    writes.push([movedId, next?.plan_rank !== undefined ? (prev.plan_rank + next.plan_rank) / 2 : prev.plan_rank + 1]);
  else {
    let r = 0;
    for (const c of items.slice(0, i + 1)) {
      r = c.id !== movedId && c.plan_rank !== undefined ? c.plan_rank : r + 1;
      if (c.id === movedId || c.plan_rank === undefined) writes.push([c.id, r]);
    }
  }
  return writes;
}
