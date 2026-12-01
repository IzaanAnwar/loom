import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const root = fileURLToPath(new URL('../../.e2e/', import.meta.url));
/** LOOM_BIN, else the debug build in CARGO_TARGET_DIR (a worktree's own build folder under `loom lock run heavy`), else
 *  loom/target, as tests/hooks.test.sh finds it. */
export const bin =
  process.env.LOOM_BIN ??
  (process.env.CARGO_TARGET_DIR
    ? `${process.env.CARGO_TARGET_DIR}/debug/loom`
    : fileURLToPath(new URL('../../../loom/target/debug/loom', import.meta.url)));
export const SESSION = 'e2e-session-0001';

/** loom as the owner in their own terminal: no agent markers, and a config with no agent ancestors. */
export function env(extra: Record<string, string> = {}): NodeJS.ProcessEnv {
  const e: NodeJS.ProcessEnv = {
    ...process.env,
    LOOM_DB: `${root}loom.db`,
    LOOM_NOW: '2026-11-03T12:00:00Z',
    LOOM_TOKEN_STORE: 'file',
    LOOM_CONFIG: `${root}loom.toml`,
    // The scratch database is born without the owner proof (D-648), so a run from an agent's shell (no terminal) is
    // still the owner here, as the cargo suites' databases are.
    LOOM_OWNER_PROOF: 'off',
    ...extra,
  };
  for (const k of ['LOOM_SESSION', 'LOOM_AGENT', 'LOOM_RUN', 'LOOM_ACTOR', 'CLAUDECODE', 'CLAUDE_CODE_SESSION_ID']) {
    if (!(k in extra)) delete e[k];
  }
  return e;
}

/** A fresh one-time sign-in path from `loom ui --print-url`. */
export function signIn(): string {
  const { url } = loom<{ url: string }>(['ui', '--print-url', '--port', String(process.env.LOOM_E2E_PORT ?? 7979)]);
  return new URL(url).pathname + new URL(url).search;
}

/** `loom --json <args>` against the e2e database. */
export function loom<T = unknown>(args: string[], extra: Record<string, string> = {}): T {
  return JSON.parse(execFileSync(bin, ['--json', ...args], { env: env(extra), encoding: 'utf8' })) as T;
}

export interface Seeded {
  alerts: string;
  retry: string;
  docs: string;
  planned: string;
  someday: string;
  builder: string;
  reviewer: string;
  decision: string;
}

export function seeded(): Seeded {
  return JSON.parse(readFileSync(`${root}seeded.json`, 'utf8')) as Seeded;
}
