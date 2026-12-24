// The page's types against what loom's core really sends: answers recorded from the core (test/core/*.json) are
// type-checked as literals against core.ts, so a field the core renames, adds or drops fails here.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';
import { TownModel } from './model';
import type { TownDelta, TownSnapshot } from './types';

const HERE = dirname(fileURLToPath(import.meta.url));
const CORE = join(HERE, 'core.ts');
const RECORDED = join(HERE, '../../test/core');
const SAMPLES = [
  { file: 'snapshot.json', type: 'TownSnapshot' },
  { file: 'delta.json', type: 'TownDelta' },
  { file: 'empty.json', type: 'TownDelta' },
];

/** Type errors when `json` is assigned, as an object literal, to `type` from core.ts. */
function typeErrors(json: string, type: string): string[] {
  const probe = join(HERE, '__probe__.ts');
  const source = `import type { ${type} } from './core';\nexport const value: ${type} = ${json};\n`;
  const options: ts.CompilerOptions = { strict: true, noEmit: true, target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext, moduleResolution: ts.ModuleResolutionKind.Bundler, skipLibCheck: true, types: [] };
  const host = ts.createCompilerHost(options);
  const read = host.readFile.bind(host),
    exists = host.fileExists.bind(host),
    get = host.getSourceFile.bind(host);
  host.readFile = (f) => (f === probe ? source : read(f));
  host.fileExists = (f) => f === probe || exists(f);
  host.getSourceFile = (f, v, ...rest) => (f === probe ? ts.createSourceFile(f, source, v) : get(f, v, ...rest));
  const program = ts.createProgram([probe, CORE], options, host);
  return ts.getPreEmitDiagnostics(program).map((d) => ts.flattenDiagnosticMessageText(d.messageText, ' '));
}

describe('the core contract', () => {
  it('the checker catches a field the core does not send', () => {
    const cursor = '{ "epoch": "e", "seq": 1, "tick": 1, "v": 1 }';
    expect(typeErrors(`{ "cursor": ${cursor}, "ops": [] }`, 'TownDelta')).toEqual([]);
    expect(typeErrors(`{ "cursor": { "epoch": "e", "seq": 1, "v": 1 }, "ops": [] }`, 'TownDelta').join()).toMatch(/tick/);
    expect(typeErrors(`{ "cursor": ${cursor}, "ops": [{ "op": "res-", "id": "a", "why": "left" }] }`, 'TownDelta')).not.toEqual([]);
  });

  for (const s of SAMPLES)
    it(`${s.file}, as the core sent it, is a ${s.type}`, (ctx) => {
      const path = join(RECORDED, s.file);
      if (!existsSync(path)) ctx.skip();
      expect(typeErrors(readFileSync(path, 'utf8'), s.type)).toEqual([]);
    });

  it("the page holds the core's town and takes its delta", (ctx) => {
    const snap = join(RECORDED, 'snapshot.json'),
      delta = join(RECORDED, 'delta.json');
    if (!existsSync(snap) || !existsSync(delta)) ctx.skip();
    const s = JSON.parse(readFileSync(snap, 'utf8')) as TownSnapshot;
    const m = new TownModel(s);
    expect(m.residents.size).toBe(s.residents.length);
    const d = JSON.parse(readFileSync(delta, 'utf8')) as TownDelta;
    m.apply(d);
    expect(m.cursor).toEqual(d.resync?.cursor ?? d.cursor);
  });
});
