// How each scene pose reads as a body pose, for every look.
import type { Pose as RigPose } from '../motion';
import type { Pose } from './spec';

export const RIG_POSE: Record<Pose, RigPose> = { type: 'type', lean: 'lean', sleep: 'sleep', wait: 'wait', raise: 'raise', coffee: 'coffee', talk: 'talk', blocked: 'wait', away: 'sleep' };

/** Walking speed, metres a second: a stroll across a street; a longer way hurries, so no walk takes much over
 *  `WALK_SECS`. */
export const WALK_MAX = 2.6;
export const HURRY_MAX = 16;
export const WALK_SECS = 3.5;

/** How fast a resident goes to cover `dist` metres. */
export const walkTop = (dist: number) => Math.min(HURRY_MAX, Math.max(WALK_MAX, dist / WALK_SECS));

/** About how long a walk of `dist` metres takes, seconds, with the start and the stop. */
export const walkSecs = (dist: number) => dist / walkTop(dist) + 0.6;
