import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
// @ts-expect-error a plain node script, without types
import { CONTRACT, OUT, coreTypes } from '../../scripts/core-types.mjs';

describe("the page reads the core's own types", () => {
  it('core.ts is the town types block of loom/CONTRACT.md, unedited', () => {
    expect(readFileSync(OUT, 'utf8')).toBe(coreTypes(readFileSync(CONTRACT, 'utf8')));
  });
});
