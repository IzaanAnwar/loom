// usage: node .shot.mjs <path> <name> [width] [scheme] [actions-js]
import { chromium } from '@playwright/test';
const [path = '/', name = 'home', width = '1600', scheme = 'light', act = ''] = process.argv.slice(2);
const out = '/private/tmp/claude-501/-Users-owner-Work-acme/42e9a6f4-aa9e-4aa4-843e-0b583344dd89/scratchpad/shots/';
const b = await chromium.launch();
const p = await b.newPage({ viewport: { width: Number(width), height: 1000 }, colorScheme: scheme });
const errs = [];
p.on('pageerror', (e) => errs.push(e.message));
p.on('console', (m) => m.type() === 'error' && errs.push(m.text()));
await p.goto('http://localhost:5180' + path);
await p.waitForTimeout(1500);
if (act) { await eval(`(async () => { ${act} })()`); await p.waitForTimeout(800); }
await p.screenshot({ path: `${out}${name}-${width}-${scheme}.png`, fullPage: false });
if (errs.length) console.log('ERRORS', errs.join('\n'));
await b.close();
