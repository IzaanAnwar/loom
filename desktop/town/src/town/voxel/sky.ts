// The sky (one sphere, one shader) and the hour's light: every value the hour sets, as numbers and colours that
// ease from one hour to the next. Day, golden hour, night and the two storms are keys; the hour picks or blends them.
import * as THREE from 'three';
import { FINISH_PARS, finishUniforms, type VoxelUniforms } from './shader';

const C = (v: string) => new THREE.Color(v);

export interface LightKey {
  top: THREE.Color;
  bot: THREE.Color;
  sun: THREE.Color;
  sunI: number;
  hemiSky: THREE.Color;
  hemiGround: THREE.Color;
  hemiI: number;
  fog: THREE.Color;
  fogSun: THREE.Color;
  fogAmt: number;
  exposure: number;
  sat: number;
  con: number;
  lift: THREE.Color;
  gain: THREE.Color;
  glow: number;
  stars: number;
  moon: number;
  disc: number;
  waterDeep: THREE.Color;
  waterShallow: THREE.Color;
  cloud: number;
}

export type Lighting = LightKey & { dir: THREE.Vector3 };

export const KEYS: Record<'day' | 'gold' | 'night' | 'storm' | 'stormNight', LightKey> = {
  day: { top: C('#4E9FE0'), bot: C('#CFE6F0'), sun: C('#FFF0D4'), sunI: 3.7, hemiSky: C('#BFD9FF'), hemiGround: C('#8FA672'), hemiI: 0.8, fog: C('#CFE2EC'), fogSun: C('#FFF0D6'), fogAmt: 0.4, exposure: 0.84, sat: 1.12, con: 1.1, lift: C('#000000'), gain: C('#FFFFFF'), glow: 1.0, stars: 0, moon: 0, disc: 1, waterDeep: C('#1D6E9C'), waterShallow: C('#4CC3C9'), cloud: 0 },
  gold: { top: C('#6E9AD8'), bot: C('#FFD3A0'), sun: C('#FFB36B'), sunI: 3.1, hemiSky: C('#B7C6EE'), hemiGround: C('#B99A78'), hemiI: 1.0, fog: C('#F3CFA6'), fogSun: C('#FFB879'), fogAmt: 0.6, exposure: 1.05, sat: 1.14, con: 1.07, lift: C('#0A0306'), gain: C('#FFF1E2'), glow: 1.1, stars: 0, moon: 0, disc: 1, waterDeep: C('#2B5E8E'), waterShallow: C('#5AB9C0'), cloud: 0 },
  night: { top: C('#060B24'), bot: C('#1D2A55'), sun: C('#9DB4FF'), sunI: 0.55, hemiSky: C('#425A92'), hemiGround: C('#151A28'), hemiI: 0.9, fog: C('#1A2448'), fogSun: C('#2A3866'), fogAmt: 0.55, exposure: 1.35, sat: 1.05, con: 1.04, lift: C('#03060F'), gain: C('#E8EEFF'), glow: 1.7, stars: 1, moon: 1, disc: 0, waterDeep: C('#0B1E3E'), waterShallow: C('#1D4C6E'), cloud: 0 },
  storm: { top: C('#3C4450'), bot: C('#7E8892'), sun: C('#C9D2DD'), sunI: 0.9, hemiSky: C('#93A0AE'), hemiGround: C('#4E5C48'), hemiI: 1.0, fog: C('#77818C'), fogSun: C('#8C96A0'), fogAmt: 0.9, exposure: 0.82, sat: 0.74, con: 1.12, lift: C('#030407'), gain: C('#E8EEF4'), glow: 1.4, stars: 0, moon: 0, disc: 0, waterDeep: C('#24394A'), waterShallow: C('#4D6C74'), cloud: 0.6 },
  stormNight: { top: C('#0E1219'), bot: C('#252C37'), sun: C('#7F8CA8'), sunI: 0.4, hemiSky: C('#2E3748'), hemiGround: C('#151A22'), hemiI: 0.85, fog: C('#1C222C'), fogSun: C('#262E3A'), fogAmt: 0.8, exposure: 1.35, sat: 0.85, con: 1.03, lift: C('#020305'), gain: C('#E6EBF2'), glow: 1.6, stars: 0, moon: 0, disc: 0, waterDeep: C('#0E1A26'), waterShallow: C('#24394A'), cloud: 0.25 },
};

function mixKey(a: LightKey, b: LightKey, t: number): LightKey {
  const o: Record<string, THREE.Color | number> = {};
  for (const k of Object.keys(KEYS.day) as (keyof LightKey)[]) {
    const x = a[k],
      y = b[k];
    o[k] = x instanceof THREE.Color ? x.clone().lerp(y as THREE.Color, t) : x + ((y as number) - x) * t;
  }
  return o as unknown as LightKey;
}

/** The sun's direction: east at six, high at noon, west at half past seven; the moon sits high in the west. */
export function sunDirFor(hour: number, night: boolean): THREE.Vector3 {
  if (night) return new THREE.Vector3(-0.42, 0.78, 0.46).normalize();
  const h = ((hour % 24) + 24) % 24,
    a = Math.PI * Math.max(0, Math.min(1, (h - 6) / 13.5));
  return new THREE.Vector3(Math.cos(a) * 0.95, Math.sin(a) * 0.78 + 0.08, 0.24).normalize();
}

/** How golden the day is at `hour`: 0 with the sun high, 1 near sunrise and sunset. */
export function goldOf(hour: number): number {
  const elev = Math.asin(sunDirFor(hour, false).y);
  return 1 - THREE.MathUtils.smoothstep(elev, 0.32, 0.72);
}

export function lightingFor({ hour, night, storm }: { hour: number; night: boolean; storm: boolean }): Lighting {
  const dir = sunDirFor(hour, night);
  const k = storm ? (night ? KEYS.stormNight : KEYS.storm) : night ? KEYS.night : mixKey(KEYS.day, KEYS.gold, goldOf(hour));
  return { ...k, dir };
}

export interface Sky {
  mesh: THREE.Mesh;
  uniforms: { uTop: { value: THREE.Color }; uBot: { value: THREE.Color }; uSunCol: { value: THREE.Color }; uDisc: { value: number }; uStars: { value: number }; uMoon: { value: number } };
  dispose(): void;
}

export function makeSky(U: VoxelUniforms): Sky {
  const uniforms = { uTop: { value: new THREE.Color() }, uBot: { value: new THREE.Color() }, uSunCol: { value: new THREE.Color() }, uDisc: { value: 1 }, uStars: { value: 0 }, uMoon: { value: 0 } };
  const mat = new THREE.ShaderMaterial({
    uniforms: { ...finishUniforms(U), ...uniforms },
    vertexShader: /* glsl */ `varying vec3 vDir; void main() { vDir = position; vec4 p = projectionMatrix * modelViewMatrix * vec4(position, 1.0); gl_Position = p.xyww; }`,
    fragmentShader: /* glsl */ `${FINISH_PARS}
  uniform vec3 uTop; uniform vec3 uBot; uniform vec3 uSunCol; uniform float uDisc; uniform float uStars; uniform float uMoon; varying vec3 vDir;
  float h3(vec3 p) { return fract(sin(dot(p, vec3(12.9898, 78.233, 37.719))) * 43758.5453); }
  void main() {
    vec3 d = normalize(vDir); float h = d.y;
    vec3 c = mix(uBot, uTop, pow(clamp(h, 0.0, 1.0), 0.55));
    c = mix(c, uFogColor, clamp(-h * 3.0, 0.0, 1.0));
    float s = max(dot(d, uSunDir), 0.0);
    c += uSunCol * (pow(s, 10.0) * 0.28 + pow(s, 90.0) * 0.5) * uDisc;
    c = mix(c, uSunCol * 3.0, smoothstep(0.99935, 0.99955, s) * uDisc);
    // stars: one pixel each on a fixed grid, only above the haze
    vec3 q = floor(d * 220.0); float st = step(0.9965, h3(q)) * smoothstep(0.08, 0.35, h) * uStars;
    c += vec3(0.9, 0.93, 1.0) * st * (0.4 + 0.6 * h3(q + 7.0));
    c = mix(c, vec3(1.6, 1.62, 1.7), smoothstep(0.99955, 0.9997, s) * uMoon);
    gl_FragColor = vec4(loomGrade(c), 1.0);
    #include <colorspace_fragment>
  }`,
    side: THREE.BackSide,
    depthWrite: false,
  });
  const mesh = new THREE.Mesh(new THREE.SphereGeometry(1000, 32, 16), mat);
  // on the far plane and drawn after the town: only the pixels nothing covers are shaded
  mesh.renderOrder = 9;
  mesh.frustumCulled = false;
  mesh.raycast = () => {};
  mesh.onBeforeRender = (_r, _s, cam) => mesh.position.copy(cam.position);
  return {
    mesh,
    uniforms,
    dispose() {
      mesh.geometry.dispose();
      mat.dispose();
    },
  };
}

/** Eases every value from where it is to the hour's over `secs`; step() says whether it is still moving. */
export class Light {
  private cur: Lighting | null = null;
  private from: Lighting | null = null;
  private to: Lighting | null = null;
  private k = 1;
  private secs = 1.2;
  private lastDir = new THREE.Vector3();
  /** Called when the sun has turned far enough to show in the shadows. */
  onSun: ((dir: THREE.Vector3) => void) | null = null;

  constructor(
    private readonly U: VoxelUniforms,
    private readonly sky: Sky,
    private readonly sun: THREE.DirectionalLight,
    private readonly hemi: THREE.HemisphereLight,
  ) {}

  get target(): Lighting | null {
    return this.to ?? this.cur;
  }

  set(target: Lighting, secs = 0) {
    if (!this.cur || secs <= 0) {
      this.cur = target;
      this.to = null;
      this.k = 1;
      this.apply();
      return;
    }
    this.from = this.cur;
    this.to = target;
    this.k = 0;
    this.secs = secs;
  }

  step(dt: number): boolean {
    if (!this.from || !this.to) return false;
    this.k = Math.min(1, this.k + dt / this.secs);
    const e = this.k * this.k * (3 - 2 * this.k);
    this.cur = { ...mixKey(this.from, this.to, e), dir: this.from.dir.clone().lerp(this.to.dir, e).normalize() };
    if (this.k >= 1) this.to = null;
    this.apply();
    return true;
  }

  private apply() {
    const c = this.cur!,
      U = this.U,
      su = this.sky.uniforms;
    U.sunDir.value.copy(c.dir);
    this.sun.color.copy(c.sun);
    this.sun.intensity = c.sunI;
    this.hemi.color.copy(c.hemiSky);
    this.hemi.groundColor.copy(c.hemiGround);
    this.hemi.intensity = c.hemiI;
    U.fogColor.value.copy(c.fog);
    U.fogSun.value.copy(c.fogSun);
    U.fogRange.value.z = c.fogAmt;
    U.exposure.value = c.exposure;
    U.grade.value.x = c.sat;
    U.grade.value.y = c.con;
    U.lift.value.copy(c.lift);
    U.gain.value.copy(c.gain);
    U.glowBoost.value = c.glow;
    U.cloud.value = c.cloud;
    U.waterDeep.value.copy(c.waterDeep);
    U.waterShallow.value.copy(c.waterShallow);
    U.skyTop.value.copy(c.top);
    U.skyBot.value.copy(c.bot);
    U.sunCol.value.copy(c.sun);
    su.uTop.value.copy(c.top);
    su.uBot.value.copy(c.bot);
    su.uSunCol.value.copy(c.sun);
    su.uStars.value = c.stars;
    su.uMoon.value = c.moon;
    su.uDisc.value = c.disc;
    // the shadow map and the field's sun line follow the sun once it has turned far enough to show
    if (this.onSun && c.dir.angleTo(this.lastDir) > 0.01) {
      this.lastDir.copy(c.dir);
      this.onSun(c.dir);
    }
  }
}
