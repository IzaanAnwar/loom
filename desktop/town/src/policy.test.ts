import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const here = (p: string) => readFileSync(fileURLToPath(new URL(p, import.meta.url)), 'utf8');
const metaPolicy = (html: string) => html.match(/http-equiv="Content-Security-Policy" content="([^"]+)"/)?.[1];

describe('the page reaches no network', () => {
  const swift = here('../../macos/Sources/Loom/Pages/OfficeBridge.swift').match(/static let policy = "([^"]+)"/)?.[1];

  it('the page carries the policy the app sends, word for word', () => {
    expect(swift).toContain("connect-src 'none'");
    expect(metaPolicy(here('../index.html'))).toBe(swift);
  });

  it('the test page runs under the same policy', () => {
    expect(metaPolicy(here('../harness.html'))).toBe(swift);
  });
});
