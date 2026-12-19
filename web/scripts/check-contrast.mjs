// LOOM-202: every text colour token reads at 4.5:1 or more on every surface it sits on, in light and dark (WCAG AA).
import { readFileSync } from 'node:fs';

const css = readFileSync(new URL('../src/styles/tokens.css', import.meta.url), 'utf8');
const TEXT = ['--text', '--text-2', '--text-3', '--accent', '--accent-ink', '--red-ink', '--amber-ink', '--green-ink', '--waiting-ink'];
const SURFACES = ['--g0', '--g1', '--g2', '--g3', '--g4', '--surface-overlay'];
/** LOOM-646: status marks (icons, the parts bar) read at 3:1 on the surfaces they sit on: cards, columns, panels. */
const MARKS = ['--status-building', '--status-waiting', '--status-pr', '--teal', '--green', '--bar-idle'];
const MARK_SURFACES = ['--g0', '--g1', '--g2', '--surface-overlay'];

/** The `--name: #hex` pairs of one block, references to the scale resolved. */
function block(start) {
  const body = css.slice(css.indexOf('{', start) + 1, css.indexOf('\n}', start));
  const vars = {};
  for (const m of body.matchAll(/(--[a-z0-9-]+):\s*([^;]+);/g)) vars[m[1]] = m[2].trim();
  return vars;
}
const light = block(css.indexOf(':root {'));
if (!light['--surface-overlay']) throw new Error('--surface-overlay is missing from the light tokens');
const dark = { ...light, ...block(css.indexOf(":root[data-theme='dark']")) };

function hex(vars, name, seen = 0) {
  const v = vars[name];
  if (!v || seen > 4) throw new Error(`${name} has no colour`);
  const ref = /^var\((--[a-z0-9-]+)\)$/.exec(v);
  return ref ? hex(vars, ref[1], seen + 1) : v;
}
function lum(h) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
const ratio = (a, b) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};

const bad = [];
for (const [theme, vars] of [['light', light], ['dark', dark]]) {
  for (const t of TEXT) {
    for (const s of SURFACES) {
      const r = ratio(hex(vars, t), hex(vars, s));
      if (r < 4.5) bad.push(`${theme}: ${t} on ${s} is ${r.toFixed(2)}:1`);
    }
  }
}
for (const [theme, vars] of [['light', light], ['dark', dark]]) {
  for (const t of MARKS) {
    for (const s of MARK_SURFACES) {
      const r = ratio(hex(vars, t), hex(vars, s));
      if (r < 3) bad.push(`${theme}: mark ${t} on ${s} is ${r.toFixed(2)}:1 (needs 3:1)`);
    }
  }
}
if (bad.length) {
  console.error(`Contrast too low:\n  ${bad.join('\n  ')}`);
  process.exit(1);
}
console.log(
  `contrast: ${TEXT.length} text tokens on ${SURFACES.length} surfaces at 4.5:1 or more, ${MARKS.length} status marks on ${MARK_SURFACES.length} at 3:1 or more, light and dark`,
);
