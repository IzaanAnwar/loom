// A character on the stage: a roommate, a helper or You, with where it is, what it is doing and its labels'
// state. The stage moves actors; the tag layout reads and lifts their labels.
import type * as THREE from 'three';
import type { Rig } from './characters';
import type { End, Point } from './layout';
import type { Joints } from './motion';

export type Place = 'seat' | 'walking' | 'visit' | 'door' | 'coffee';

export interface Walk {
  pts: Point[];
  len: number;
  d: number;
  v: number;
  face?: number;
  then?: () => void;
}

export interface Actor {
  handle: string;
  /** The session it belongs to; itself for a roommate. */
  lead: string;
  isLead: boolean;
  isYou: boolean;
  hue: string;
  rig: Rig;
  pos: Point;
  rot: number;
  place: Place;
  /** Helper seat 0-5, -1 for a roommate's own desk. */
  seat: number;
  walk: Walk | null;
  fade: { t: number; done: boolean; then: () => void } | null;
  trail: boolean;
  bubble: string;
  bubbleUntil: number;
  waveUntil: number;
  hop: number;
  drop: number;
  phase: number;
  beat: number;
  j: Partial<Record<keyof Joints | 'lift' | 'turn' | 'labelY', number>>;
  doorSpot: number;
  coffeeSpot: number;
  pendingCoffee: number;
  leaving: boolean;
  appear: boolean;
  vanish: boolean;
  opacity: number;
  carried: boolean;
  lookAt: Actor | null;
  visitUntil: number;
  visitTo: Actor | null;
  visitFrom: End | null;
  shownTag: string;
  shownBubble: string;
  /** The tag's measured size in pixels (0 until measured) and how far it is lifted to clear other tags. */
  tagW: number;
  tagH: number;
  tagLift: number;
  bubW: number;
  bubH: number;
  /** Its footprint trail's colour, its hue lightened. */
  trailColor: THREE.Color;
  /** Where its tag is on screen this frame, and how much it matters (lower first). */
  sx: number;
  sy: number;
  rank: number;
  talking: boolean;
}
