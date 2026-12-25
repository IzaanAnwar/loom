// The block look's shared shader pieces: one set of uniforms that every material reads (so one write reaches them
// all), the finish every shader ends with (fog toward the sun, exposure, a fitted ACES curve, then a small grade
// and vignette) and the light field's lookups. Tone mapping runs here, in the materials, so there is no post pass.
import * as THREE from 'three';

export interface VoxelUniforms {
  glowBoost: { value: number };
  time: { value: number };
  /** The light field (see light.ts): blurred heights for occlusion, the sun's shadow line, raw height. */
  field: { value: THREE.Texture | null };
  fieldMin: { value: THREE.Vector2 };
  fieldInv: { value: number };
  aoAmount: { value: number };
  /** 1 on the Low tier: buildings and trees take their sun shadow from the field instead of a shadow map. */
  fieldShadow: { value: number };
  /** Storm shade drifting over the ground, and the lightning flash. */
  cloud: { value: number };
  flash: { value: number };
  sunDir: { value: THREE.Vector3 };
  fogColor: { value: THREE.Color };
  fogSun: { value: THREE.Color };
  /** Fog start, end (metres) and amount. */
  fogRange: { value: THREE.Vector3 };
  exposure: { value: number };
  /** Saturation, contrast, vignette. */
  grade: { value: THREE.Vector4 };
  res: { value: THREE.Vector2 };
  lift: { value: THREE.Color };
  gain: { value: THREE.Color };
  waterDeep: { value: THREE.Color };
  waterShallow: { value: THREE.Color };
  skyTop: { value: THREE.Color };
  skyBot: { value: THREE.Color };
  sunCol: { value: THREE.Color };
  /** Water pixels a metre, so the sea steps like the blocks. */
  waterPixels: { value: number };
}

export function makeUniforms(): VoxelUniforms {
  return {
    glowBoost: { value: 1 },
    time: { value: 0 },
    field: { value: null },
    fieldMin: { value: new THREE.Vector2(-80, -80) },
    fieldInv: { value: 1 / 160 },
    aoAmount: { value: 1 },
    fieldShadow: { value: 0 },
    cloud: { value: 0 },
    flash: { value: 0 },
    sunDir: { value: new THREE.Vector3(0.5, 0.7, 0.4).normalize() },
    fogColor: { value: new THREE.Color('#DDEAF0') },
    fogSun: { value: new THREE.Color('#FFE2B8') },
    fogRange: { value: new THREE.Vector3(150, 520, 0.5) },
    exposure: { value: 1 },
    grade: { value: new THREE.Vector4(1.08, 1.06, 0.16, 0) },
    res: { value: new THREE.Vector2(1920, 1080) },
    lift: { value: new THREE.Color(0, 0, 0) },
    gain: { value: new THREE.Color(1, 1, 1) },
    waterDeep: { value: new THREE.Color('#1D6E9C') },
    waterShallow: { value: new THREE.Color('#4CC3C9') },
    skyTop: { value: new THREE.Color('#5FAEE8') },
    skyBot: { value: new THREE.Color('#E9F3F2') },
    sunCol: { value: new THREE.Color('#FFF1D8') },
    waterPixels: { value: 4 },
  };
}

export const FINISH_PARS = /* glsl */ `
uniform vec3 uFogColor; uniform vec3 uFogSun; uniform vec3 uSunDir; uniform vec3 uFogRange; uniform float uExposure;
uniform vec4 uGrade; uniform vec3 uLift; uniform vec3 uGain; uniform vec2 uRes;
vec3 loomAces(vec3 x) { return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0); }
vec3 loomFog(vec3 c, vec3 wp) {
  vec3 v = wp - cameraPosition; float d = length(v); v /= max(d, 1e-4);
  float f = smoothstep(uFogRange.x, uFogRange.y, d) * uFogRange.z * exp(-max(wp.y, 0.0) * 0.015);
  return mix(c, mix(uFogColor, uFogSun, pow(max(dot(v, uSunDir), 0.0), 5.0)), f);
}
vec3 loomGrade(vec3 c) {
  c = loomAces(c * uExposure);
  float l = dot(c, vec3(0.2126, 0.7152, 0.0722));
  c = mix(vec3(l), c, uGrade.x);
  c = pow(max(c, 0.0) / 0.18, vec3(uGrade.y)) * 0.18;
  c = c * uGain + uLift * (1.0 - c);
  // a soft vignette: the corners settle a little, so the eye rests on the middle of the town
  vec2 sp = gl_FragCoord.xy / uRes - 0.5; c *= 1.0 - uGrade.z * dot(sp, sp) * 1.6;
  return clamp(c, 0.0, 1.0);
}`;

export const FIELD_PARS = /* glsl */ `
uniform sampler2D uField; uniform vec2 uFieldMin; uniform float uFieldInv; uniform float uAOAmount; uniform float uFieldShadow;
uniform float uCloud; uniform float uFlash; uniform float uTime;
float loomHash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float loomNoise(vec2 p) { vec2 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
  return mix(mix(loomHash(i), loomHash(i + vec2(1, 0)), f.x), mix(loomHash(i + vec2(0, 1)), loomHash(i + vec2(1, 1)), f.x), f.y); }
// the same noise with its slope (value, d/dx, d/dy) from the same four hashes
vec3 loomNoiseD(vec2 p) { vec2 i = floor(p), f = fract(p), u = f * f * (3.0 - 2.0 * f), du = 6.0 * f * (1.0 - f);
  float a = loomHash(i), b = loomHash(i + vec2(1, 0)), c = loomHash(i + vec2(0, 1)), d = loomHash(i + vec2(1, 1)), k = a - b - c + d;
  return vec3(a + (b - a) * u.x + (c - a) * u.y + k * u.x * u.y, du.x * (b - a + k * u.y), du.y * (c - a + k * u.x)); }`;

/** The finish's uniforms, under the names the GLSL above uses. */
export const finishUniforms = (U: VoxelUniforms) => ({ uFogColor: U.fogColor, uFogSun: U.fogSun, uSunDir: U.sunDir, uFogRange: U.fogRange, uExposure: U.exposure, uGrade: U.grade, uLift: U.lift, uGain: U.gain, uRes: U.res });

/** The light field's and weather's uniforms, under the GLSL names. */
export const fieldUniforms = (U: VoxelUniforms) => ({ uField: U.field, uFieldMin: U.fieldMin, uFieldInv: U.fieldInv, uAOAmount: U.aoAmount, uFieldShadow: U.fieldShadow, uCloud: U.cloud, uFlash: U.flash, uTime: U.time });
