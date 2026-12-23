import { execFileSync, spawn } from 'node:child_process';
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { SESSION, bin, env, loom, root, type Seeded } from './loom';

type Id = { work: { id: string } };

/** A fresh database seeded through the real CLI, then the real `loom serve` on it. */
export default async function setup() {
  rmSync(root, { recursive: true, force: true });
  mkdirSync(root, { recursive: true });
  const config = readFileSync(new URL('../../../loom/fixtures/test-loom.toml', import.meta.url), 'utf8');
  writeFileSync(
    `${root}loom.toml`,
    config.replace('ancestors = ["claude"]', 'ancestors = []').replace(/^clones = .*$/m, `clones = "${root}clones"`),
  );
  mkdirSync(`${root}clones/acme-cert-manager`, { recursive: true });
  writeFileSync(
    `${root}clones/acme-cert-manager/REVIEW.md`,
    '# Review guide\n\n## What failure looks like here\n- A quote that differs from the charge.\n\n## Always full review\n- `db/migration/**`\n',
  );
  writeFileSync(
    `${root}alerts.md`,
    '## Outcome\nOwners get an email 14 days before a certificate expires.\n\n- [x] template\n- [ ] job\n',
  );

  const w = (title: string, extra: string[]) =>
    loom<Id>(['work', 'new', title, '--repo', 'acme-app', '--type', 'feature', ...(extra.includes('--horizon') ? [] : ['--horizon', 'now']), ...extra]).work.id;
  const alerts = w('Expiring-certificate alerts', [
    '--priority', 'high', '--risk', 'medium', '--area', 'notifications', '--domain', 'billing',
    '--proof', 'Unit tests for the 14-day window', '--proof', 'QA inbox receives the alert',
    '--body-file', `${root}alerts.md`,
  ]);
  const retry = w('DNS retry with backoff', ['--priority', 'medium']);
  const docs = w('Tidy the runbook', ['--state', 'backlog', '--priority', 'low']);
  const planned = w('Export alerts to CSV', ['--horizon', 'next', '--state', 'backlog']);
  const someday = w('Dark-mode alert emails', ['--horizon', 'later', '--state', 'backlog']);

  const s = { LOOM_SESSION: SESSION };
  execFileSync(bin, ['hook', 'session-start'], {
    env: env(),
    input: JSON.stringify({ session_id: SESSION, cwd: '/repo/acme-app', source: 'startup', hook_event_name: 'SessionStart' }),
  });
  const builder = loom<{ id: string }>(
    ['run', 'start', '--work', alerts, '--kind', 'builder', '--agent-id', 'agent-b1', '--branch', 'item-1-expiry-alerts', '--domain', 'billing'],
    s,
  ).id;
  const reviewer = loom<{ id: string }>(
    ['run', 'start', '--work', alerts, '--kind', 'reviewer', '--agent-id', 'agent-r1', '--parent', builder],
    s,
  ).id;
  const decision = loom<{ id: string }>(
    ['decide', 'ask', 'Approve the reminder email copy', 'Approve it, or say what to change', `${alerts} merge`,
      '--kind', 'approval', '--situation', 'The 14-day reminder email is written and tested',
      '--option', 'Approve', '--does', 'the email ships with the alerts', '--option', 'Change the copy', '--does', 'the builder rewrites it first', '--work', alerts],
    { ...s, LOOM_AGENT: 'agent-b1' },
  ).id;

  const server = spawn(bin, ['serve', '--no-sync', '--port', String(process.env.LOOM_E2E_PORT ?? 7979)], {
    env: env(),
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  await new Promise<void>((resolve, reject) => {
    server.once('exit', (code) => reject(new Error(`loom serve exited ${code}`)));
    server.stdout!.once('data', () => resolve());
  });
  const out: Seeded = { alerts, retry, docs, planned, someday, builder, reviewer, decision };
  writeFileSync(`${root}seeded.json`, JSON.stringify(out));
  return () => {
    server.kill();
  };
}
