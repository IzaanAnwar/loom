// loom's town feed as the page reads it: `town.snapshot` and `town.next {cursor}`. The shapes are the core's own
// (core.ts, from loom/CONTRACT.md); every number comes from loom, and the page draws, it never counts.
export type * from './core';
import type { ResidentView } from './core';

/** A session's home lot, in world metres. */
export type Lot = NonNullable<ResidentView['lot']>;
