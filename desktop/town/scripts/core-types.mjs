// Writes src/town/core.ts from the town's types in loom/CONTRACT.md, so the page reads the core's own shapes.
// Run `node scripts/core-types.mjs` after the contract changes; a unit test fails while they differ.
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
export const CONTRACT = join(here, '../../../loom/CONTRACT.md');
export const OUT = join(here, '../src/town/core.ts');

const HEADER = `// The town's types as loom's core sends them, copied from loom/CONTRACT.md ("The town (desktop)") by
// scripts/core-types.mjs. Do not edit: change the contract and run the script.
`;

/** The TypeScript block under the contract's town section, with each type exported. */
export function coreTypes(contract) {
  const section = contract.slice(contract.indexOf('## The town (desktop)'));
  const start = section.indexOf('```ts\n');
  if (start < 0) throw new Error('the contract has no town types block');
  const body = section.slice(start + 6, section.indexOf('\n```', start + 6));
  return HEADER + body.replace(/^type /gm, 'export type ') + '\n';
}

if (process.argv[1] === fileURLToPath(import.meta.url)) writeFileSync(OUT, coreTypes(readFileSync(CONTRACT, 'utf8')));
