// The sea: one quad and one fragment shader, no reflection pass. The surface is cut into 25 cm water pixels; each
// pixel takes a normal from two scrolling noise layers, so the sea shimmers in steps like the blocks around it.
// Colour comes from depth (read from the light field: turquoise over the shelf, deep blue beyond), the sky it
// reflects (fresnel), a sharp sun glint and a band of foam where the shelf meets the beach.
import * as THREE from 'three';
import { FIELD_PARS, FINISH_PARS, fieldUniforms, finishUniforms, type VoxelUniforms } from './shader';

export function seaMaterial(U: VoxelUniforms): THREE.ShaderMaterial {
  return new THREE.ShaderMaterial({
    uniforms: { ...finishUniforms(U), ...fieldUniforms(U), uDeep: U.waterDeep, uShallow: U.waterShallow, uSkyTop: U.skyTop, uSkyBot: U.skyBot, uSunCol: U.sunCol, uPix: U.waterPixels },
    vertexShader: /* glsl */ `varying vec3 vW; void main() { vec4 w = modelMatrix * vec4(position, 1.0); vW = w.xyz; gl_Position = projectionMatrix * viewMatrix * w; }`,
    fragmentShader: /* glsl */ `${FIELD_PARS}
${FINISH_PARS}
  uniform vec3 uDeep; uniform vec3 uShallow; uniform vec3 uSkyTop; uniform vec3 uSkyBot; uniform vec3 uSunCol; uniform float uPix;
  varying vec3 vW;
  void main() {
    vec2 q = uPix > 0.0 ? (floor(vW.xz * uPix) + 0.5) / uPix : vW.xz;
    float t = uTime;
    vec2 a = q * 0.32 + vec2(t * 0.05, t * 0.03), b = q * 0.85 - vec2(t * 0.04, -t * 0.065);
    // the slope of two noise layers, as a difference across 0.7 of each layer
    vec2 g = 0.7 * (loomNoiseD(a).yz + 0.6 * loomNoiseD(b).yz);
    float dx = g.x, dz = g.y;
    vec3 v = normalize(cameraPosition - vW);
    float far = smoothstep(120.0, 420.0, length(cameraPosition - vW));
    vec3 n = normalize(vec3(-dx * 0.4 * (1.0 - 0.7 * far), 1.0, -dz * 0.4 * (1.0 - 0.7 * far)));
    vec2 fuv = (q - uFieldMin) * uFieldInv;
    float inF = step(0.0, fuv.x) * step(fuv.x, 1.0) * step(0.0, fuv.y) * step(fuv.y, 1.0);
    vec4 fld = mix(vec4(-6.0), texture2D(uField, fuv) * 48.0 - 6.0, inF);
    float depth = vW.y - fld.a, soft = vW.y - fld.g;
    vec3 body = mix(uShallow, uDeep, smoothstep(0.2, 2.6, depth) * 0.55 + smoothstep(0.5, 3.4, soft) * 0.45);
    float fres = 0.03 + 0.97 * pow(1.0 - max(dot(n, v), 0.0), 5.0);
    vec3 r = reflect(-v, n);
    vec3 sky = mix(uSkyBot, uSkyTop, clamp(r.y * 1.4, 0.0, 1.0));
    vec3 c = mix(body, sky * 0.8, clamp(fres * 0.7 + 0.03, 0.0, 0.45));
    c += uSunCol * pow(max(dot(r, uSunDir), 0.0), 220.0) * 3.0;
    // little light sparks: the brightest water pixels, a few at a time
    c += uSunCol * 0.12 * step(0.95, loomNoise(q * 1.7 + t * 0.4)) * smoothstep(0.0, 0.6, uSunDir.y) * (1.0 - far);
    // foam along the beach, breathing in and out
    float foam = step(depth, 0.75) * step(soft + 0.1 * sin(t * 0.9 + q.x * 0.45 + q.y * 0.3), 0.1) * inF;
    c = mix(c, vec3(0.93, 0.96, 0.97) * (0.2 + 0.7 * uSunCol), foam * 0.85);
    c *= 1.0 - uCloud * 0.6 * smoothstep(0.35, 0.75, loomNoise(vW.xz * 0.035 + vec2(t * 0.03, t * 0.012)));
    c += uFlash * 0.35;
    gl_FragColor = vec4(loomGrade(loomFog(c, vW)), 1.0);
    #include <colorspace_fragment>
  }`,
  });
}

/** The sea around an island centred on z = cz. */
export function makeSea(mat: THREE.Material, cz: number, y = -2.5): THREE.Mesh {
  const g = new THREE.PlaneGeometry(900, 900);
  g.rotateX(-Math.PI / 2);
  const m = new THREE.Mesh(g, mat);
  m.name = 'sea';
  // after the town, so the depth test skips the water under the island before it is shaded
  m.renderOrder = 8;
  m.position.set(0, y, cz);
  m.raycast = () => {};
  return m;
}
