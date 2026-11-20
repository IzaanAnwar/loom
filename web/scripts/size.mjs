import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { gzipSync } from 'node:zlib';

// What a page load fetches: index.html and every file it or its static imports reach. Chunks only a dynamic
// import() reaches (the doc reader's diagram and highlighting libraries) load on demand and have their own budget.
const LIMIT = 150 * 1024;
const LAZY_LIMIT = 2048 * 1024;
const root = new URL('../dist/', import.meta.url).pathname;
const files = [];
const walk = (dir) => {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p);
    else files.push(p.slice(root.length));
  }
};
walk(root);

const eager = new Set(['index.html']);
const queue = ['index.html'];
const refs = (text, file) => {
  const out = [];
  if (file.endsWith('.html')) for (const m of text.matchAll(/(?:src|href)="\/?([^"]+)"/g)) out.push(m[1]);
  if (file.endsWith('.js')) {
    for (const m of text.matchAll(/(?:^|[;}\s])import\s*(?:[\w${},*\s]+from\s*)?["']\.\/([^"']+)["']/g)) out.push(`assets/${m[1]}`);
  }
  return out.filter((f) => files.includes(f));
};
while (queue.length) {
  const f = queue.pop();
  for (const r of refs(readFileSync(join(root, f), 'utf8'), f)) {
    if (!eager.has(r)) {
      eager.add(r);
      queue.push(r);
    }
  }
}

let total = 0;
let lazy = 0;
for (const f of files) {
  const gz = gzipSync(readFileSync(join(root, f)), { level: 9 }).length;
  if (eager.has(f)) {
    total += gz;
    console.log(`${(gz / 1024).toFixed(1).padStart(7)} KB gz  ${f}`);
  } else lazy += gz;
}
console.log(`${(total / 1024).toFixed(1).padStart(7)} KB gz  page load (limit ${LIMIT / 1024} KB)`);
console.log(`${(lazy / 1024).toFixed(1).padStart(7)} KB gz  on demand (limit ${LAZY_LIMIT / 1024} KB)`);
if (total > LIMIT || lazy > LAZY_LIMIT) {
  console.error('bundle over budget');
  process.exit(1);
}
