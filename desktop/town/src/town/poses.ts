// How each scene pose reads as a body pose, for every look.
import type { Pose as RigPose } from '../motion';
import type { Pose } from './spec';

export const RIG_POSE: Record<Pose, RigPose> = { type: 'type', lean: 'lean', sleep: 'sleep', wait: 'wait', door: 'wave', blocked: 'wait', away: 'sleep' };
