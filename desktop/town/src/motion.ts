// Motion rules: every joint follows its target with exponential smoothing from its current value, so a new
// target can interrupt a move at any frame. Under reduced motion nothing eases, loops stop and walks become
// fades. Pure numbers: the stage applies them to three.js objects.

export type Pose = 'type' | 'lean' | 'sleep' | 'wave' | 'bye' | 'wait' | 'talk' | 'coffee' | 'walk' | 'carry' | 'raise';

/** Joint targets in radians, and the body's height. */
export interface Joints {
  body: number;
  torsoX: number;
  headX: number;
  headZ: number;
  aLx: number;
  aLz: number;
  aRx: number;
  aRz: number;
  lLt: number;
  lRt: number;
  lLk: number;
  lRk: number;
  /** 0 seated in the chair, 1 standing beside it. */
  standOff: number;
}

export const SEATED: ReadonlySet<Pose> = new Set(['type', 'lean', 'sleep', 'raise']);

/** The share of the way to its target a value moves this frame: 1 (a jump) under reduced motion. */
export function ease(dt: number, k: number, reduced: boolean): number {
  return reduced ? 1 : 1 - Math.exp(-dt * k);
}

/** One smoothing step from the current value. */
export function follow(current: number | undefined, target: number, share: number): number {
  return current === undefined ? target : current + (target - current) * share;
}

/** Where each joint heads for a pose at loop phase `ph`. `walked` is the distance walked so far; `scale` the
 *  character's size, so a seated body sinks into the chair. Loops (typing, breathing, waving) stop when reduced. */
export function poseTargets(pose: Pose, ph: number, scale: number, reduced: boolean, walked = 0): Joints {
  const loop = reduced ? 0 : 1;
  const seated = SEATED.has(pose);
  const t: Joints = {
    body: seated ? 0.53 / scale - 0.06 : 0.6,
    torsoX: 0,
    headX: 0,
    headZ: 0,
    aLx: 0,
    aLz: 0.06,
    aRx: 0,
    aRz: -0.06,
    lLt: 0,
    lRt: 0,
    lLk: 0,
    lRk: 0,
    standOff: 0,
  };
  const sit = { lLt: -1.5, lRt: -1.5, lLk: 1.45, lRk: 1.45 };
  switch (pose) {
    case 'type':
      Object.assign(t, sit, {
        torsoX: 0.1,
        headX: 0.12 + Math.sin(ph * 2.1) * 0.03 * loop,
        aLx: -1.25 + Math.sin(ph * 17) * 0.09 * loop,
        aRx: -1.25 + Math.sin(ph * 17 + 2) * 0.09 * loop,
      });
      break;
    case 'lean':
      Object.assign(t, { torsoX: -0.3, headX: -0.18, aLx: -2.65, aLz: 0.55, aRx: -2.65, aRz: -0.55, lLt: -1.25, lRt: -1.25, lLk: 1.1, lRk: 1.1 });
      break;
    case 'raise':
      // seated at the desk, one hand up high and swaying a little: a question for the owner
      Object.assign(t, sit, { torsoX: 0.04, headX: -0.12, aLx: -1.2, aRx: -3.05, aRz: -0.12 + Math.sin(ph * 3) * 0.14 * loop });
      break;
    case 'sleep':
      Object.assign(t, sit, { torsoX: 0.5, headX: 0.42, headZ: 0.28, aLx: -1.05, aRx: -1.05 });
      break;
    case 'wave':
    case 'bye':
      Object.assign(t, { standOff: 1, aRx: -2.95, aRz: -0.2 + Math.sin(ph * 8) * 0.38 * loop, aLx: 0.05 });
      t.body += Math.abs(Math.sin(ph * 4)) * 0.035 * loop;
      break;
    case 'wait':
      Object.assign(t, { aRx: -2.85, aRz: -0.12 + Math.sin(ph * 2.2) * 0.1 * loop, aLx: 0.05, aLz: 0.12, headX: -0.18 });
      t.body += Math.sin(ph * 2.2) * 0.012 * loop;
      break;
    case 'talk':
      Object.assign(t, { aRx: -0.75 + Math.sin(ph * 4) * 0.3 * loop, aRz: -0.3, aLx: -0.2, headX: -0.05, headZ: Math.sin(ph * 2.5) * 0.08 * loop });
      break;
    case 'coffee':
      Object.assign(t, { aRx: -1.6, aRz: -0.35, aLx: -0.1, headX: loop && Math.sin(ph * 0.9) > 0.85 ? -0.35 : 0 });
      break;
    case 'walk': {
      const sw = Math.sin(walked * 3.1) * loop;
      Object.assign(t, { lLt: sw * 0.62, lRt: -sw * 0.62, lLk: Math.max(0, -sw) * 0.9, lRk: Math.max(0, sw) * 0.9, aLx: -sw * 0.55, aRx: sw * 0.55, torsoX: 0.06 });
      t.body += Math.abs(Math.cos(walked * 3.1)) * 0.045 * loop;
      break;
    }
    case 'carry': {
      const kick = Math.sin(ph * 11) * loop;
      Object.assign(t, {
        lLt: kick * 0.7,
        lRt: -kick * 0.7,
        lLk: 0.5 + Math.sin(ph * 11 + 1) * 0.4 * loop,
        lRk: 0.5 - Math.sin(ph * 11 + 1) * 0.4 * loop,
        aLx: -2.6 + Math.sin(ph * 8) * 0.3 * loop,
        aLz: 0.5,
        aRx: -2.6 - Math.sin(ph * 8) * 0.3 * loop,
        aRz: -0.5,
        headX: 0.15,
      });
      break;
    }
  }
  return t;
}

/** Eyes: shut asleep, a blink every few seconds on the character's own beat, open under reduced motion. */
export function eyeOpen(pose: Pose, t: number, beat: number, reduced: boolean): number {
  if (pose === 'sleep') return 0.12;
  if (reduced) return 1;
  return (t + beat * 7) % (3.4 + beat) < 0.13 ? 0.12 : 1;
}

/** Walking speed along a path: accelerates, then slows to land on the end. */
export function walkSpeed(v: number, dt: number, remain: number, vmax: number): number {
  return Math.min(vmax, v + dt * 9, Math.sqrt(2 * 5 * Math.max(0, remain)) + 0.25);
}

/** A reduced-motion move fades out, jumps, and fades in, this long each way (seconds). */
export const FADE_HALF = 0.15;

/** The opacity `t` seconds into a reduced-motion move. */
export function fadeAt(t: number): number {
  return t < FADE_HALF ? 1 - t / FADE_HALF : Math.min(1, (t - FADE_HALF) / FADE_HALF);
}
