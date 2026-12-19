// A live board on demo data for looking at the UI: seeds a scratch database through the real CLI and hooks,
// runs `loom serve` on it with a fake `gh` (PRs, reviews, comments, commits, issues, deploys and comment
// mirroring all answer from scripts/demo-gh.mjs) and serves the web app from Vite with the API proxied and signed
// in. Nothing touches the real database or GitHub.
//
//   pnpm demo            # http://localhost:5180
//   LOOM_DEMO_PORT=5181 LOOM_DEMO_API_PORT=7981 pnpm demo
import { execFileSync, spawn } from 'node:child_process';
import { chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { deflateSync } from 'node:zlib';
import { createServer } from 'vite';

const web = fileURLToPath(new URL('..', import.meta.url));
const repo = fileURLToPath(new URL('../..', import.meta.url));
const root = `${web}.demo/`;
const bin = process.env.LOOM_BIN ?? `${repo}loom/target/debug/loom`;
const apiPort = Number(process.env.LOOM_DEMO_API_PORT ?? 7980);
const webPort = Number(process.env.LOOM_DEMO_PORT ?? 5180);
const OWNER = 'acme';

rmSync(root, { recursive: true, force: true });
mkdirSync(`${root}bin`, { recursive: true });
const config = readFileSync(`${repo}loom/fixtures/test-loom.toml`, 'utf8')
  .replace('ancestors = ["claude"]', 'ancestors = []')
  .replace('interval = "2m"', 'interval = "1m"')
  .replace(/^clones = .*$/m, `clones = "${root}clones"`)
  // LOOM-655: search reads the demo's own Claude account folders (one transcript of the owner's chats), not yours.
  .replace('transcripts = ["~/.claude-work/projects/*"]', 'transcripts = []')
  .replace('accounts = ""', `accounts = "${root}accounts/.claude*"`)
  .replace('docs = ["~/Work/acme/briefs/**/*.md", "~/.claude-work/projects/*/memory/*.md"]', 'docs = []');
writeFileSync(`${root}loom.toml`, config);

const env = (extra = {}) => {
  // A scratch database: owner acts here need no Touch ID (D-648), which a database records only when it is created.
  const e = { ...process.env, LOOM_DB: `${root}loom.db`, LOOM_CONFIG: `${root}loom.toml`, LOOM_TOKEN_STORE: 'file', LOOM_OWNER_PROOF: 'off', ...extra };
  e.PATH = `${root}bin:${process.env.PATH}`;
  e.CLAUDE_PID = String(process.pid);
  for (const k of ['LOOM_SESSION', 'LOOM_AGENT', 'LOOM_RUN', 'LOOM_ACTOR', 'CLAUDECODE', 'CLAUDE_CODE_SESSION_ID', 'LOOM_NOW']) {
    if (!(k in extra)) delete e[k];
  }
  return e;
};
const T = Date.now();
const minsAgo = (m) => new Date(T - m * 60_000).toISOString();
const daysAgo = (d) => minsAgo(d * 1440);
/** GitHub's own format: seconds, no milliseconds. */
const gh = (m) => minsAgo(m).replace(/\.\d{3}Z$/, 'Z');
const at = (iso) => ({ LOOM_NOW: iso });
const loom = (args, extra = {}) => JSON.parse(execFileSync(bin, ['--json', ...args], { env: env(extra), encoding: 'utf8' }) || 'null');
const hook = (name, input, extra = {}) =>
  execFileSync(bin, ['hook', name], { env: env(extra), input: JSON.stringify(input), encoding: 'utf8' });

// Clones with tagged history, so `release record` and the tags-containing lookups work as they do for real.
const git = (dir, args, date) =>
  execFileSync('git', ['-C', dir, '-c', 'user.name=Demo', '-c', 'user.email=demo@example.test', ...args], {
    encoding: 'utf8',
    env: { ...process.env, GIT_AUTHOR_DATE: date, GIT_COMMITTER_DATE: date },
  }).trim();
const app = `${root}clones/acme-app`;
mkdirSync(app, { recursive: true });
execFileSync('git', ['init', '-q', '-b', 'release', app]);
git(app, ['commit', '-q', '--allow-empty', '-m', 'chore: start'], daysAgo(20));
git(app, ['tag', 'rel-v0.3.20'], daysAgo(20));

// Items, created over the last weeks so lead times and the weekly charts have shape.
const ids = {};
const w = (key, title, args, createdDaysAgo) => {
  const horizon = args.includes('--horizon') ? [] : ['--horizon', 'now'];
  ids[key] = loom(['work', 'new', title, '--type', 'feature', ...horizon, ...args], at(daysAgo(createdDaysAgo))).work.id;
  return ids[key];
};
const body = (key, md) => {
  writeFileSync(`${root}${key}.md`, md);
  return ['--body-file', `${root}${key}.md`];
};
w('template', 'Alert email template', ['--repo', 'acme-app', '--priority', 'medium', '--area', 'notifications',
  '--proof', 'Template renders in Gmail and Outlook'], 12);
w('alerts', 'Expiring-certificate alerts', ['--repo', 'acme-app', '--priority', 'high', '--area', 'notifications',
  '--proof', 'Unit tests for the 14-day window', '--proof', 'QA inbox receives the alert', '--proof', 'Owner approves the copy',
  ...body('alerts', '## Outcome\nOwners get an email 14 days and 3 days before a certificate expires, so nothing lapses silently.\n\n## Notes\n- Reuse the template from the last release.\n- The 3-day reminder also goes to the billing contact.\n')], 9);
w('settings', 'Alert settings page', ['--repo', 'acme-app', '--priority', 'medium', '--area', 'ui',
  '--proof', 'Settings saved on QA'], 8);
w('digest', 'Weekly alert digest', ['--repo', 'acme-app', '--priority', 'medium', '--area', 'ui',
  '--proof', 'Digest renders on mobile'], 6);
w('split', 'Split the alert module', ['--repo', 'acme-app', '--priority', 'low', '--area', 'refactor'], 5);
w('navbar', 'Landing navbar rework', ['--repo', 'acme-landing', '--priority', 'high', '--area', 'ui',
  '--proof', 'Half-width layout holds', ...body('navbar', 'The navbar collapses badly at half width. Rework it to two clear rows on tablets and a sheet on phones.\n')], 4);
w('faq', 'Pricing FAQ copy', ['--repo', 'acme-landing', '--priority', 'medium', '--area', 'docs',
  '--proof', 'FAQ live on QA'], 7);
w('schedule', 'Alert schedule picker', ['--repo', 'acme-app', '--priority', 'high', '--area', 'ui',
  '--proof', 'Schedule saved on QA'], 2);
w('dnssec', 'DNSSEC DS rollover', ['--repo', 'acme-domains', '--priority', 'urgent', '--area', 'dns'], 6);
w('runbook', 'Tidy the PowerDNS runbook', ['--repo', 'acme-dns-infra', '--state', 'backlog', '--priority', 'low', '--area', 'docs'], 10);
w('billing', 'Usage invoice line for managed certificates', ['--repo', 'acme-cert-manager', '--priority', 'high',
  '--area', 'billing', '--domain', 'billing', '--risk', 'high', '--blocked-by', ids.alerts,
  '--proof', 'Invoice preview shows the line', '--proof', 'Stripe test invoice matches'], 5);
w('retry', 'Notifier retries SMTP 4xx with backoff', ['--repo', 'acme-notifier', '--priority', 'high', '--area', 'notifications',
  '--proof', 'Retry test covers 421 and 451'], 3);
w('metrics', 'Renewal metrics for cert-manager', ['--repo', 'acme-cert-manager', '--priority', 'medium', '--area', 'metrics'], 4);
w('counter', 'Expose the renewal counter', ['--repo', 'acme-cert-manager', '--priority', 'medium', '--area', 'metrics',
  '--parent', ids.metrics, '--proof', 'Counter on /metrics'], 4);
w('panel', 'Grafana panel for renewals', ['--repo', 'acme-cert-manager', '--priority', 'low', '--area', 'metrics',
  '--parent', ids.metrics, '--state', 'backlog', '--blocked-by', ids.counter], 4);
loom(['work', 'block', ids.runbook, '--reason', 'waits on the PowerDNS 5.1.5 rollout']);
// An epic at risk for real: a part blocked from outside the epic shows its reason on the progress row.
loom(['work', 'block', ids.counter, '--reason', 'the metrics endpoint waits on the platform team opening port 9102']);
// The Planned page: next and later, an old untriaged backlog item on now, and a stale one.
w('csv', 'Export alerts to CSV', ['--repo', 'acme-app', '--horizon', 'next', '--priority', 'medium', '--area', 'notifications', '--state', 'backlog'], 9);
w('sso', 'SAML single sign-on for teams', ['--repo', 'acme-app', '--horizon', 'next', '--priority', 'high', '--area', 'auth', '--state', 'backlog'], 12);
w('webhook', 'Webhook on certificate renewal', ['--repo', 'acme-cert-manager', '--horizon', 'next', '--area', 'notifications', '--state', 'backlog'], 6);
w('ratelimit', 'Rate-limit RDAP lookups per account', ['--repo', 'acme-rdap', '--horizon', 'next', '--priority', 'low', '--area', 'api'], 3);
w('darkmail', 'Dark-mode alert emails', ['--repo', 'acme-app', '--horizon', 'later', '--area', 'notifications', '--state', 'backlog'], 20);
w('ipv6', 'IPv6 for the DNS edge', ['--repo', 'acme-dns-infra', '--horizon', 'later', '--priority', 'low', '--area', 'dns', '--state', 'backlog'], 75);
w('i18n', 'Translate the landing page', ['--repo', 'acme-landing', '--horizon', 'later', '--area', 'docs', '--state', 'backlog'], 90);
w('oldidea', 'Certificate inventory import from CSV', ['--repo', 'acme-app', '--state', 'backlog', '--area', 'import'], 30);
loom(['work', 'plan', ids.sso, '--horizon', 'next', '--rank', '1'], at(daysAgo(2)));
loom(['work', 'plan', ids.csv, '--horizon', 'next', '--rank', '2'], at(daysAgo(2)));
const lower = (k) => ids[k].toLowerCase();

// Merged history in the app clone: two releases, each with a merge.
git(app, ['commit', '-q', '--allow-empty', '-m', `Merge pull request #9001 from ${OWNER}/${lower('template')}-alert-template`], daysAgo(8));
const sha549 = git(app, ['rev-parse', 'HEAD'], daysAgo(8));
git(app, ['tag', 'rel-v0.3.21'], daysAgo(6));
git(app, ['commit', '-q', '--allow-empty', '-m', `Merge pull request #9002 from ${OWNER}/${lower('settings')}-alert-settings`], daysAgo(2));
const sha555 = git(app, ['rev-parse', 'HEAD'], daysAgo(2));
git(app, ['tag', 'rel-v0.3.22'], daysAgo(1));
const sha87 = 'a87f00d1e2c3b4a5968778695a4b3c2d1e0f9a87';

// Sessions and their agents. Earlier runs ended (with models and tokens) before today's live ones started.
const S = { loom: 'demo-0001-loom-builder', landing: 'demo-0002-landing-navbar', cm: 'demo-0003-cm-billing', dns: 'demo-0004-dns-ops' };
// LOOM-655: the owner asked "what is status" in two sessions of a second account; search finds each time and lands in
// the conversation.
{
  const chat = (sid, rows) => {
    const dir = `${root}accounts/.claude-work/projects/-w-acme`;
    mkdirSync(dir, { recursive: true });
    const line = ([who, text, mins]) => JSON.stringify(who === 'you'
      ? { type: 'user', origin: { kind: 'human' }, timestamp: minsAgo(mins), message: { role: 'user', content: text } }
      : { type: 'assistant', timestamp: minsAgo(mins), message: { role: 'assistant', content: [{ type: 'text', text }] } });
    writeFileSync(`${dir}/${sid}.jsonl`, rows.map(line).join('\n') + '\n');
  };
  chat(S.loom, [
    ['you', 'pick up ITEM-2 and get the expiry alerts to QA', 300],
    ['agent', 'On it: ITEM-2 has a PR open; QA deploy waits on review.', 298],
    ['you', 'what is status', 180],
    ['agent', 'ITEM-2 is in review with CI green; the reminder email copy waits on your approval (D-1).', 179],
    ['you', 'ok, ping me when QA passes', 170],
    ['agent', 'Will do.', 169],
  ]);
  chat(S.dns, [
    ['you', 'what is status of the DS rollover?', 90],
    ['agent', 'The DS rollover test fails when the signature validity is under 7 days; the fix is in ITEM-9.', 89],
    ['you', 'what is status', 30],
    ['agent', 'ITEM-9 is building; the DNSSEC question D-3 waits on you.', 29],
  ]);
}
const startSession = (sid, cwd, when) =>
  hook('session-start', { session_id: sid, cwd, source: 'startup', transcript_path: `/tmp/${sid}.jsonl`, hook_event_name: 'SessionStart' }, at(when));
startSession(S.loom, repo, minsAgo(240));
startSession(S.landing, '/Users/owner/Work/acme/.worktrees/landing-navbar', minsAgo(70));
startSession(S.cm, '/Users/owner/Work/acme/.worktrees/cm-billing', minsAgo(200));
startSession(S.dns, '/Users/owner/Work/acme/.worktrees/dns-runbook', minsAgo(150));
loom(['session', 'name', 'loom builder', '--session', S.loom]);
loom(['session', 'name', 'landing navbar', '--session', S.landing]);
loom(['session', 'name', 'cm billing', '--session', S.cm]);
loom(['session', 'name', 'dns ops', '--session', S.dns]);
loom(['session', 'claim-orchestrator', '--session', S.loom]);

const pastRun = (sid, work, kind, model, startDays, mins, outcome, summary, tokens) => {
  const begin = daysAgo(startDays);
  const run = loom(['run', 'start', '--work', ids[work], '--kind', kind, '--model', model, '--agent-id', `past-${work}-${kind}-${startDays}`],
    { LOOM_SESSION: sid, ...at(begin) });
  loom(['usage', 'add', '--run', run.id, '--in', String(tokens[0]), '--out', String(tokens[1])], at(begin));
  loom(['run', 'stop', run.id, '--outcome', outcome, '--summary', summary],
    { LOOM_SESSION: sid, ...at(new Date(Date.parse(begin) + mins * 60_000).toISOString()) });
};
pastRun(S.loom, 'template', 'builder', 'claude-opus-5-5', 11, 50, 'completed', 'Template merged in #9001; QA inbox shows it.', [410_000, 22_000]);
pastRun(S.loom, 'settings', 'builder', 'claude-opus-5-5', 7, 70, 'failed', 'cargo test failed: 3 settings tests, the form posts without a CSRF token.', [260_000, 14_000]);
pastRun(S.loom, 'settings', 'builder', 'claude-opus-5-5', 6, 90, 'completed', 'Settings page merged in #9002.', [520_000, 31_000]);
pastRun(S.loom, 'settings', 'reviewer', 'claude-sonnet-5', 6, 20, 'completed', 'Reviewed #9002: one nit, approved.', [120_000, 6_000]);
pastRun(S.landing, 'faq', 'builder', 'claude-sonnet-5', 5, 30, 'completed', 'FAQ copy in #9005.', [90_000, 5_000]);
pastRun(S.loom, 'alerts', 'builder', 'claude-opus-5-5', 3, 120, 'completed', 'First cut of the window and the job; PR #9003 open.', [700_000, 44_000]);
pastRun(S.cm, 'retry', 'builder', 'claude-opus-5-5', 1, 40, 'failed', 'The retry test hangs: the fake SMTP server never answers 451.', [180_000, 9_000]);

const sub = (sid, agent, type, when, work, kind = 'builder') => {
  hook('subagent-start', { session_id: sid, agent_id: agent, agent_type: type, cwd: repo, hook_event_name: 'SubagentStart', transcript_path: `/tmp/${sid}.jsonl` }, at(when));
  loom(['run', 'bind', agent, '--work', ids[work], ...(kind === 'builder' ? [] : ['--kind', kind])], { LOOM_SESSION: sid });
};
sub(S.loom, 'agent-builder-1', 'general-purpose', minsAgo(50), 'alerts');
sub(S.loom, 'agent-reviewer-1', 'code-reviewer', minsAgo(20), 'alerts', 'reviewer');
sub(S.landing, 'agent-builder-3', 'general-purpose', minsAgo(60), 'navbar');
sub(S.landing, 'agent-builder-4', 'general-purpose', minsAgo(40), 'digest');
sub(S.cm, 'agent-builder-5', 'general-purpose', minsAgo(190), 'retry');
sub(S.dns, 'agent-reviewer-2', 'code-reviewer', minsAgo(140), 'dnssec', 'reviewer');

const bash = (sid, agent, command, when, extra = {}) =>
  hook('post-tool', { session_id: sid, agent_id: agent, cwd: repo, hook_event_name: 'PostToolUse', tool_name: 'Bash', tool_use_id: `t-${Math.random()}`,
    tool_input: { command, ...extra.input }, tool_response: { stdout: extra.stdout ?? '', stderr: '', ...extra.response } }, at(when));
bash(S.loom, 'agent-builder-1', 'cargo test --test alerts', minsAgo(3));
bash(S.loom, 'agent-reviewer-1', 'pnpm e2e', minsAgo(4), { input: { run_in_background: true }, response: { backgroundTaskId: 'bg-77' } });
bash(S.landing, 'agent-builder-3', 'pnpm build', minsAgo(1));
bash(S.landing, 'agent-builder-4', 'git status', minsAgo(6));
bash(S.cm, 'agent-builder-5', 'cargo test -p notifier retry', minsAgo(185));
hook('stop-failure', { session_id: S.landing, agent_id: 'agent-builder-4', error: 'rate_limit', error_details: 'Claude usage limit reached', hook_event_name: 'StopFailure' }, at(minsAgo(5)));
hook('subagent-stop', { session_id: S.dns, agent_id: 'agent-reviewer-2', hook_event_name: 'SubagentStop', last_assistant_message: 'Reviewed domains#9007: the DS TTL handling looks right; one question on the rollback path.' }, at(minsAgo(120)));
loom(['usage', 'sample', '--window', 'five_hour', '--pct', '100', '--resets-at', new Date(T + 95 * 60_000).toISOString()]);
loom(['usage', 'sample', '--window', 'seven_day', '--pct', '64']);

loom(['decide', 'ask', 'Approve the reminder email copy', 'Approve it, or say what to change', `${ids.alerts} merge`,
  '--situation', 'The copy is on the PR preview; legal already read it.',
  '--kind', 'approval', '--option', 'Approve', '--does', 'The PR merges with this copy',
  '--option', 'Change the copy', '--does', 'The builder rewrites it from your note', '--work', ids.alerts], { LOOM_SESSION: S.loom, LOOM_AGENT: 'agent-builder-1', ...at(minsAgo(45)) });
loom(['decide', 'ask', 'Which navbar layout ships first?', 'Pick one; screenshots are on the PR', `${ids.navbar} build`,
  '--situation', 'Both layouts are built; only one ships this week.',
  '--option', 'Compact', '--does', 'The compact navbar ships first',
  '--option', 'Two rows', '--does', 'The two-row navbar ships first', '--work', ids.navbar], { LOOM_SESSION: S.landing, LOOM_AGENT: 'agent-builder-3', ...at(minsAgo(30)) });
loom(['decide', 'ask', 'Run the billing migration on QA', 'Run: scripts/qa-migrate.sh V141', `${ids.billing} QA`,
  '--situation', 'The migration is merged; QA waits for it.', '--kind', 'command', '--work', ids.billing], { LOOM_SESSION: S.cm, ...at(minsAgo(120)) });

// The Roadmap: two more epics (the alerts work on now, team accounts on next), an agent's added child waiting as
// proposed, and an agent's plan for the transfer lock waiting on the owner's approval.
for (const k of ['template', 'settings', 'digest']) loom(['work', 'edit', ids[k], '--parent', ids.alerts], at(daysAgo(3)));
loom(['work', 'new', 'Alert when the renewal job stalls', '--type', 'feature', '--repo', 'acme-cert-manager', '--parent', ids.alerts,
  '--area', 'notifications'], { LOOM_SESSION: S.loom, ...at(minsAgo(35)) });
w('teams', 'Team accounts', ['--repo', 'acme-app', '--horizon', 'next', '--priority', 'high', '--area', 'auth',
  '--proof', 'A second user signs in to the same account on QA'], 8);
loom(['work', 'edit', ids.sso, '--parent', ids.teams], at(daysAgo(2)));
w('invite', 'Invite teammates by email', ['--repo', 'acme-app', '--horizon', 'next', '--parent', ids.teams, '--area', 'auth',
  '--proof', 'Invite email arrives on QA'], 2);
w('roles', 'Roles: owner, admin, viewer', ['--repo', 'acme-app', '--horizon', 'next', '--parent', ids.teams, '--area', 'auth',
  '--blocked-by', ids.invite], 2);
w('transfer', 'Domain transfer-out lock', ['--repo', 'acme-domains', '--horizon', 'later', '--priority', 'medium', '--area', 'domains'], 5);
writeFileSync(`${root}transfer-plan.toml`, [
  '[plan]\noutcome = "A customer can lock a domain against transfer-out"\nask = "add a transfer lock"\nintegration_owner = "owner"',
  '[[item]]\nkey = "lock"\ntitle = "Lock flag on the domain record"\nrepo = "acme-domains"\ntype = "feature"\naccountable = "bo"\nsecond = "ana"\nproofs = ["A locked domain refuses a transfer in QA"]\nestimate = { low = 1, likely = 2, high = 3 }',
  '[[item]]\nkey = "ui"\ntitle = "Lock toggle on the domain page"\nrepo = "acme-app"\ntype = "feature"\naccountable = "ana"\nsecond = "bo"\nblocked_by = ["lock"]\nproofs = ["A customer turns the lock on in QA and a transfer is refused"]\nestimate = { low = 1, likely = 1, high = 2 }',
  '[[item]]\nkey = "mail"\ntitle = "Email the owner when a transfer is refused"\nrepo = "acme-notifier"\ntype = "feature"\naccountable = "cy"\nsecond = "ana"\nblocked_by = ["lock"]\nproofs = ["The refusal email reaches the QA inbox"]\nestimate = { low = 0.5, likely = 1, high = 2 }',
].join('\n\n') + '\n');
const transferPlan = loom(['work', 'decompose', ids.transfer, '--plan', `${root}transfer-plan.toml`, '--propose'], { LOOM_SESSION: S.dns, ...at(minsAgo(25)) });
// LOOM-637: the agent relays the owner's "go ahead" from its chat; it never counts, so Needs you keeps the plan with
// the owner's own Approve and create.
loom(['decide', 'answer', transferPlan.id, 'Approve', '--relayed', '--context', 'the owner said go ahead in chat'],
  { LOOM_SESSION: S.dns, ...at(minsAgo(20)) });

// What the fake gh answers: PRs, issues, deploys on merge commits, and each item's conversation.
const login = { me: 'owner-login', cy: 'CyOtherLogin', ana: 'ana-gh' };
const prUrl = (name, n) => `https://github.com/${OWNER}/${name}/pull/${n}`;
let node = 0;
const nid = (p) => `${p}_demo${++node}`;
const pr = (o) => ({
  repository: { nameWithOwner: `${OWNER}/${o.repo}` },
  number: o.n, title: o.title, url: prUrl(o.repo, o.n),
  state: o.merged ? 'MERGED' : o.closed ? 'CLOSED' : 'OPEN', isDraft: !!o.draft,
  createdAt: gh(o.created), updatedAt: gh(o.updated), mergedAt: o.merged ? gh(o.merged) : null, closedAt: o.merged ? gh(o.merged) : o.closed ? gh(o.closed) : null,
  body: o.body ?? '', headRefName: o.branch, headRefOid: o.head, baseRefName: o.base ?? 'release',
  author: { login: o.author ?? login.me, __typename: 'User' },
  mergeCommit: o.mergeSha ? { oid: o.mergeSha } : null,
  reviewDecision: o.decision ?? null, mergeable: 'MERGEABLE', mergeStateStatus: o.mergeState ?? 'CLEAN',
  closingIssuesReferences: { nodes: (o.closes ?? []).map(([r, num]) => ({ number: num, repository: { nameWithOwner: `${OWNER}/${r}` } })) },
  reviews: { nodes: (o.reviews ?? []).map((r) => ({ id: r.id, state: r.state, submittedAt: gh(r.at), author: { login: r.by } })) },
  commits: { nodes: [{ commit: { oid: o.head, statusCheckRollup: { state: o.ci ?? 'SUCCESS', contexts: { nodes: (o.checks ?? [['build', 'SUCCESS']]).map(([name, c]) => (
    c === 'PENDING' ? { name, status: 'IN_PROGRESS', conclusion: null, startedAt: gh(10), completedAt: null }
      : { name, status: 'COMPLETED', conclusion: c, startedAt: gh(o.updated + 15), completedAt: gh(o.updated + 5) })) } } } }] },
  reviewRequests: { nodes: (o.requested ?? []).map((l) => ({ requestedReviewer: { login: l } })) },
  files: { nodes: (o.files ?? []).map((path) => ({ path })) }, changedFiles: (o.files ?? []).length,
});
const comment = (by, m, text, url) => ({ id: nid('IC'), url, body: text, createdAt: gh(m), updatedAt: gh(m), author: { login: by } });
const review = (by, m, state, text, url, comments = []) => ({
  id: nid('PRR'), url, body: text, state, submittedAt: gh(m), createdAt: gh(m + 1), updatedAt: gh(m), author: { login: by },
  comments: { nodes: comments.map(([path, line, t]) => ({ id: nid('PRRC'), url: `${url}#discussion`, body: t, path, line, originalLine: line, createdAt: gh(m + 1), updatedAt: gh(m + 1), author: { login: by } })) },
});
const commit = (name, sha, m, headline, by = login.me) => ({ commit: { oid: sha, url: `https://github.com/${OWNER}/${name}/commit/${sha}`, messageHeadline: headline, committedDate: gh(m), author: { name: 'Builder', user: { login: by } } } });
const hex = (seed) => (seed.repeat(40) + '0'.repeat(40)).slice(0, 40);

const reviews560 = [
  { id: 'PRR_560a', state: 'CHANGES_REQUESTED', at: 2 * 1440, by: login.cy },
  { id: 'PRR_560b', state: 'COMMENTED', at: 1440, by: login.ana },
  { id: 'PRR_560c', state: 'APPROVED', at: 180, by: login.cy },
];
const open = [
  pr({ repo: 'acme-app', n: 9003, title: 'feat(alerts): expiring-certificate alerts', created: 3 * 1440, updated: 25,
    body: `Work: ${ids.alerts}\n\nAdds the 14-day and 3-day expiry windows and the reminder job.\n\n- [x] window and tests\n- [x] job\n- [ ] copy approved`,
    branch: `${lower('alerts')}-expiry-alerts`, head: hex('5a60'), reviews: reviews560, decision: 'APPROVED', ci: 'PENDING',
    checks: [['build', 'SUCCESS'], ['unit', 'SUCCESS'], ['e2e', 'PENDING']], files: ['src/alerts/window.rs', 'src/alerts/job.rs', 'src/alerts/email.html'] }),
  pr({ repo: 'acme-app', n: 9004, title: 'feat(digest): weekly alert digest', created: 2 * 1440, updated: 40, draft: true,
    body: `Work: ${ids.digest}\n\nDraft: the digest layout, no sending yet.`, branch: `${lower('digest')}-digest`, head: hex('5a61') }),
  pr({ repo: 'acme-domains', n: 9007, title: 'feat(dnssec): DS rollover', created: 4 * 1440, updated: 130, author: login.cy,
    body: `Rolls DS records with a double-signature window.\n\nWork: ${ids.dnssec}`, branch: `${lower('dnssec')}-ds-rollover`, head: hex('d120'),
    requested: [login.me], ci: 'FAILURE', checks: [['build', 'SUCCESS'], ['integration', 'FAILURE']], reviews: [{ id: 'PRR_120a', state: 'COMMENTED', at: 135, by: login.me }] }),
  pr({ repo: 'acme-app', n: 9009, title: 'feat(settings): alert schedule picker', created: 1440, updated: 30,
    body: `Work: ${ids.schedule}\n\n## Summary\n- Adds a weekday and hour picker to the alert settings page.\n- Stores the schedule in a new alert_schedules table (migration V142).\n- Existing alerts keep sending at 09:00 until someone picks a time.\n\n🤖 Generated with tools`,
    branch: `${lower('schedule')}-schedule-picker`, head: hex('5a70'), ci: 'SUCCESS', checks: [['build', 'SUCCESS'], ['unit', 'SUCCESS'], ['e2e', 'SUCCESS']],
    reviews: [{ id: 'PRR_570a', state: 'APPROVED', at: 60, by: login.ana }], decision: 'APPROVED',
    files: ['db/migration/V142__alert_schedules.sql', 'src/settings/SchedulePicker.svelte', 'src/settings/schedule.ts', 'src/settings/schedule_test.ts'] }),
  pr({ repo: 'acme-cert-manager', n: 9008, title: 'feat(metrics): renewal counter', created: 1440, updated: 90, author: login.ana,
    body: `Work: ${ids.counter}\n\nExposes certmanager_renewals_total by outcome.`, branch: `${lower('counter')}-renewal-counter`, head: hex('c301'),
    requested: [login.me] }),
];
const done = [
  pr({ repo: 'acme-app', n: 9001, title: 'feat(alerts): email template', created: 10 * 1440, updated: 8 * 1440, merged: 8 * 1440,
    body: `Work: ${ids.template}`, branch: `${lower('template')}-alert-template`, head: hex('5a49'), mergeSha: sha549,
    reviews: [{ id: 'PRR_549a', state: 'APPROVED', at: 8 * 1440 + 60, by: login.ana }] }),
  pr({ repo: 'acme-app', n: 9002, title: 'feat(settings): alert settings page', created: 6 * 1440, updated: 2 * 1440, merged: 2 * 1440,
    body: `Work: ${ids.settings}\n\nOne page for alert windows and recipients.`, branch: `${lower('settings')}-alert-settings`, head: hex('5a55'), mergeSha: sha555,
    reviews: [{ id: 'PRR_555a', state: 'APPROVED', at: 2 * 1440 + 90, by: login.ana }] }),
  pr({ repo: 'acme-landing', n: 9005, title: 'docs(pricing): FAQ copy', created: 5 * 1440, updated: 3 * 1440, merged: 3 * 1440, base: 'main',
    body: `Work: ${ids.faq}`, branch: `${lower('faq')}-pricing-faq`, head: hex('a87b'), mergeSha: sha87 }),
  pr({ repo: 'acme-domains', n: 9006, title: 'dnssec v1 (superseded)', created: 9 * 1440, updated: 6 * 1440, closed: 6 * 1440, author: login.cy,
    branch: 'dnssec-v1', head: hex('d118') }),
];

const issue = (repo, n, title, by, m, labels, assignees = []) => ({
  number: n, title, url: `https://github.com/${OWNER}/${repo}/issues/${n}`, state: 'OPEN', updatedAt: gh(m),
  repository: { nameWithOwner: `${OWNER}/${repo}` }, author: { login: by },
  assignees: { nodes: assignees.map((l) => ({ login: l })) }, labels: { nodes: labels.map((name) => ({ name })) },
});
const issues = {
  [`${OWNER}/acme-landing#9104`]: issue('acme-landing', 9104, 'Footer overlaps the cookie banner on iPad', 'a-customer', 400, ['bug']),
  [`${OWNER}/acme-app#9105`]: issue('acme-app', 9105, 'Alert emails should name the certificate SANs', 'support-bot', 2 * 1440, ['enhancement']),
  [`${OWNER}/acme-domains#9106`]: issue('acme-domains', 9106, 'Transfer-out lock shows the wrong date', login.ana, 3 * 1440, ['bug']),
  [`${OWNER}/acme-app#9101`]: issue('acme-app', 9101, 'Owners miss certificate expiries', login.cy, 2 * 1440, ['notifications']),
  [`${OWNER}/acme-dns-infra#9102`]: issue('acme-dns-infra', 9102, 'DNSSEC key rollover runbook', login.cy, 300, ['dnssec'], [login.cy]),
  [`${OWNER}/acme-notifier#9103`]: issue('acme-notifier', 9103, 'SMTP 4xx is retried forever', login.ana, 1440, ['bug'], [login.ana]),
};
const suite = (id, workflow, branch, m, conclusion = 'SUCCESS', status = 'COMPLETED') => ({
  id, status, conclusion: status === 'COMPLETED' ? conclusion : null, createdAt: gh(m + 20), updatedAt: gh(m), branch: branch ? { name: branch } : null,
  workflowRun: { url: `https://github.com/${OWNER}/runs/${id}`, event: branch ? 'push' : 'release', workflow: { name: workflow } },
});
const suites = {
  [sha549]: [suite('CS_549qa', 'Build and Deploy', 'release', 8 * 1440 - 30), suite('CS_549prod', 'Build and Deploy', null, 6 * 1440 - 30)],
  [sha555]: [suite('CS_555qa', 'Build and Deploy', 'release', 2 * 1440 - 30), suite('CS_555prod', 'Build and Deploy', null, 1440 - 30)],
  [sha87]: [suite('CS_87qa', 'Deploy', 'main', 3 * 1440 - 20)],
};

const u560 = prUrl('acme-app', 9003);
const threadItem = (o) => ({ id: nid(o.kind), url: o.url, body: o.body, createdAt: gh(o.m), updatedAt: gh(o.m), author: { login: o.by },
  comments: { nodes: o.comments ?? [] }, reviews: { nodes: o.reviews ?? [] }, commits: { nodes: o.commits ?? [] } });
const threads = {
  'acme-app': {
    i548: threadItem({ kind: 'I', url: issues[`${OWNER}/acme-app#9101`].url, by: login.cy, m: 10 * 1440,
      body: 'Two customers let certificates lapse last month. Send an email 14 days before expiry, then 3 days before.',
      comments: [
        comment(login.ana, 10 * 1440 - 60, 'The 3-day one should go to the billing contact too; they renew.', `${issues[`${OWNER}/acme-app#9101`].url}#issuecomment-1`),
        comment(login.me, 9 * 1440, `Agreed. Tracking it in loom as ${ids.alerts}.`, `${issues[`${OWNER}/acme-app#9101`].url}#issuecomment-2`),
      ] }),
    p560: threadItem({ kind: 'PR', url: u560, by: login.me, m: 3 * 1440, body: open[0].body,
      comments: [
        comment(login.ana, 1440 - 30, 'Screenshot of the email on mobile looks right.', `${u560}#issuecomment-3`),
        comment(login.me, 200, 'Fixed the midnight boundary and added the test.', `${u560}#issuecomment-4`),
      ],
      reviews: [
        review(login.cy, 2 * 1440, 'CHANGES_REQUESTED', 'The window is off by one day at midnight UTC.', u560, [
          ['src/alerts/window.rs', 42, 'This should be `<=`, or an expiry at 00:00 is missed.'],
          ['src/alerts/window_test.rs', 12, 'A test for the boundary, please.'],
        ]),
        review(login.ana, 1440, 'COMMENTED', '', u560, [['src/alerts/email.html', 18, 'Nit: the button text reads "Renew now" elsewhere.']]),
        review(login.cy, 180, 'APPROVED', 'Looks right now. Ship it after the copy approval.', u560),
      ],
      commits: [
        commit('acme-app', hex('c1a1'), 3 * 1440 + 30, `feat(alerts): 14-day expiry window (${ids.alerts})`),
        commit('acme-app', hex('c1a2'), 3 * 1440, `feat(alerts): reminder job (${ids.alerts})`),
        commit('acme-app', hex('c1a3'), 210, `fix(alerts): include midnight in the window (${ids.alerts})`),
      ] }),
    p9009: threadItem({ kind: 'PR', url: prUrl('acme-app', 9009), by: login.me, m: 1440, body: open[3].body,
      commits: [commit('acme-app', hex('c1e1'), 1440, `feat(settings): schedule picker (${ids.schedule})`)] }),
    p561: threadItem({ kind: 'PR', url: prUrl('acme-app', 9004), by: login.me, m: 2 * 1440, body: open[1].body,
      commits: [commit('acme-app', hex('c1b1'), 2 * 1440, `feat(digest): layout (${ids.digest})`)] }),
    p555: threadItem({ kind: 'PR', url: prUrl('acme-app', 9002), by: login.me, m: 6 * 1440, body: done[1].body,
      reviews: [review(login.ana, 2 * 1440 + 90, 'APPROVED', 'Clean. The CSRF fix is the right one.', prUrl('acme-app', 9002))],
      commits: [
        commit('acme-app', hex('c1c1'), 6 * 1440, `feat(settings): alert settings page (${ids.settings})`),
        commit('acme-app', hex('c1c2'), 2 * 1440 + 120, `fix(settings): send the CSRF token (${ids.settings})`),
      ] }),
    p549: threadItem({ kind: 'PR', url: prUrl('acme-app', 9001), by: login.me, m: 10 * 1440, body: done[0].body,
      reviews: [review(login.ana, 8 * 1440 + 60, 'APPROVED', 'Renders in Gmail and Outlook.', prUrl('acme-app', 9001))],
      commits: [commit('acme-app', hex('c1d1'), 10 * 1440, `feat(alerts): email template (${ids.template})`)] }),
  },
  'acme-domains': {
    p120: threadItem({ kind: 'PR', url: prUrl('acme-domains', 9007), by: login.cy, m: 4 * 1440, body: open[2].body,
      comments: [comment(login.cy, 125, 'Integration fails on the rollback path; looking.', `${prUrl('acme-domains', 9007)}#issuecomment-5`)],
      reviews: [review(login.me, 135, 'COMMENTED', 'What happens if the parent zone rejects the new DS?', prUrl('acme-domains', 9007), [
        ['internal/dnssec/rollover.go', 88, 'Retry here, or roll back to the old key?'],
      ])],
      commits: [commit('acme-domains', hex('d1a1'), 4 * 1440, 'feat(dnssec): DS rollover', login.cy)] }),
  },
  'acme-landing': {
    p87: threadItem({ kind: 'PR', url: prUrl('acme-landing', 9005), by: login.me, m: 5 * 1440, body: done[2].body,
      commits: [commit('acme-landing', hex('e1a1'), 5 * 1440, `docs(pricing): FAQ copy (${ids.faq})`)] }),
  },
  'acme-cert-manager': {
    p301: threadItem({ kind: 'PR', url: prUrl('acme-cert-manager', 9008), by: login.ana, m: 1440, body: open[4].body,
      commits: [commit('acme-cert-manager', hex('f1a1'), 1440, 'feat(metrics): renewal counter', login.ana)] }),
  },
  'acme-notifier': {
    i14: threadItem({ kind: 'I', url: issues[`${OWNER}/acme-notifier#9103`].url, by: login.ana, m: 2 * 1440,
      body: 'A 421 from the relay is retried every second until the job times out.',
      comments: [comment(login.me, 1440, `Taking it in loom as ${ids.retry}.`, `${issues[`${OWNER}/acme-notifier#9103`].url}#issuecomment-6`)] }),
  },
};
writeFileSync(`${root}gh-data.json`, JSON.stringify({ open, done, issues, suites, threads }));
writeFileSync(`${root}bin/gh`, `#!/bin/sh\nexec node "${web}scripts/demo-gh.mjs" "${root}gh-data.json" "$@"\n`);
chmodSync(`${root}bin/gh`, 0o755);

loom(['work', 'link-issue', ids.alerts, `${OWNER}/acme-app#9101`], at(minsAgo(9 * 1440)));
loom(['work', 'link-issue', ids.retry, `${OWNER}/acme-notifier#9103`], at(minsAgo(1440)));
// The first sync stores the PRs (and the teammates); the second reads their conversation, deploys and tags.
loom(['sync', 'gh']);
loom(['sync', 'gh']);
loom(['work', 'edit', ids.dnssec, '--accountable', 'cy']);
loom(['work', 'edit', ids.counter, '--accountable', 'ana']);

// LOOM-645: what the owner judges on Needs you. A UI item's PR changes the schema too: two merge gates, ready once the
// independent review passed on its head; the item carries its screenshots (a PNG in the clones folder the reader serves).
const png = (w, h, paint) => {
  const raw = Buffer.alloc((w * 3 + 1) * h);
  for (let y = 0; y < h; y++) {
    raw[y * (w * 3 + 1)] = 0;
    for (let x = 0; x < w; x++) raw.set(paint(x, y), y * (w * 3 + 1) + 1 + x * 3);
  }
  const crcTable = Array.from({ length: 256 }, (_, n) => {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    return c >>> 0;
  });
  const crc = (buf) => {
    let c = 0xffffffff;
    for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
    return (c ^ 0xffffffff) >>> 0;
  };
  const chunk = (type, data) => {
    const len = Buffer.alloc(4);
    len.writeUInt32BE(data.length);
    const body = Buffer.concat([Buffer.from(type), data]);
    const sum = Buffer.alloc(4);
    sum.writeUInt32BE(crc(body));
    return Buffer.concat([len, body, sum]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(w, 0);
  ihdr.writeUInt32BE(h, 4);
  ihdr.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]), chunk('IHDR', ihdr), chunk('IDAT', deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
};
const inBox = (x, y, [x0, y0, x1, y1]) => x >= x0 && x < x1 && y >= y0 && y < y1;
const screen = (accent) => (x, y) => {
  if (y < 48) return [30, 34, 48];
  if (inBox(x, y, [32, 80, 688, 150])) return [244, 246, 250];
  for (let i = 0; i < 7; i++) if (inBox(x, y, [48 + i * 88, 180, 120 + i * 88, 230])) return i === 2 || i === 4 ? accent : [232, 236, 244];
  if (inBox(x, y, [48, 260, 400, 300])) return [232, 236, 244];
  if (inBox(x, y, [520, 360, 672, 404])) return accent;
  return [252, 252, 253];
};
mkdirSync(`${root}clones/shots`, { recursive: true });
writeFileSync(`${root}clones/shots/schedule-desktop.png`, png(720, 450, screen([70, 84, 214])));
writeFileSync(`${root}clones/shots/schedule-phone.png`, png(360, 450, screen([70, 84, 214])));
loom(['evidence', 'add', '--work', ids.schedule, '--kind', 'screenshot', '--flag', 'ui_rubric', '--revision', hex('5a70'),
  '--note', `Desktop and phone at 1440 and 390 wide: ${root}clones/shots/schedule-desktop.png ${root}clones/shots/schedule-phone.png`],
{ LOOM_SESSION: S.landing, ...at(minsAgo(50)) });
loom(['evidence', 'add', '--work', ids.schedule, '--kind', 'manual', '--flag', 'rollback_note', '--revision', hex('5a70'),
  '--note', 'Rollback: revert the PR; V142 only adds a table, so the old code ignores it.'], { LOOM_SESSION: S.landing, ...at(minsAgo(45)) });
loom(['evidence', 'add', '--work', ids.schedule, '--kind', 'review', '--pass', '--ref', prUrl('acme-app', 9009), '--revision', hex('5a70'),
  '--note', 'Independent review, round 2 of 2: no blockers left on the head.'], { LOOM_SESSION: S.loom, ...at(minsAgo(40)) });

// A question in the pop-up's old shape: the origin leads, and its why is only "X's next step". The card heads it
// with the question and fills the why from its item. The owner answered an earlier question on the same item.
loom(['decide', 'answer', 'D-2', 'Two rows'], at(minsAgo(25)));
loom(['decide', 'ask',
  `From landing navbar, ${ids.navbar} navbar rework, round 1 of 2, distinct from D-2 (which layout ships first)`,
  `From landing navbar, ${ids.navbar} navbar rework, round 1 of 2. Both layouts are on the demo board. Before the rework goes on, I need to know what feels off to you at half width. Which of these should change first?`,
  'landing navbar\'s next step',
  '--situation', 'The two-row layout is built; at half width the CTA wraps under the logo and the menu sheet covers the page.',
  '--option', 'CTA placement', '--does', 'The CTA moves into the first row and stays visible at every width',
  '--option', 'Menu sheet', '--does', 'The phone menu becomes a half-height sheet that leaves the page visible',
  '--work', ids.navbar, '--distinct-from', 'D-2'], { LOOM_SESSION: S.landing, LOOM_AGENT: 'agent-builder-3', ...at(minsAgo(20)) });
// An ask from a session that has since ended, open four days: the card says where the answer goes and asks
// whether it is still needed.
const gone = 'demo-0005-dns-night';
startSession(gone, '/Users/owner/Work/acme/.worktrees/dns-night', daysAgo(4.2));
loom(['session', 'name', 'dns night', '--session', gone]);
loom(['decide', 'ask', `Raise the DNSSEC signature validity for ${ids.dnssec}?`, 'Raise the signature validity from 7 to 14 days?',
  'The DS rollover test fails when signatures expire mid-rollover',
  '--situation', 'Signatures last 7 days; a rollover that stalls over a weekend lets them lapse.',
  '--option', 'Raise to 14 days', '--does', 'Signatures outlive a stalled rollover; the zone is re-signed half as often',
  '--option', 'Keep 7 days', '--does', 'Nothing changes; a stalled rollover still needs someone within the week',
  '--work', ids.dnssec], { LOOM_SESSION: gone, ...at(daysAgo(4)) });
hook('session-end', { session_id: gone, reason: 'exit', hook_event_name: 'SessionEnd' }, at(daysAgo(3.9)));
// A task with values to copy and the check that follows Done.
loom(['decide', 'ask', 'Add the DNS record for the alert sender', 'Add this TXT record in the DNS provider for the alerts domain, then press Done.',
  'Alert emails from the new sender bounce until the record exists',
  '--kind', 'task', '--situation', 'The alerts domain has no SPF record yet, so the first test emails were rejected.',
  '--field', 'name=alerts.example.test', '--field', 'type=TXT', '--field', 'value=v=spf1 include:mail.example.test -all',
  '--verify', 'dig +short TXT alerts.example.test', '--work', ids.alerts], { LOOM_SESSION: S.loom, ...at(minsAgo(10)) });

const verify = (key, sha, when) => {
  writeFileSync(`${root}verify-${key}.md`, `Revision: ${sha}\nEnvironment: QA\nChecks: walked every proof on QA\nResult: each proof passed\nEvidence: https://qa.example.test/runs/${key}\nAccepted by: owner\n`);
  loom(['evidence', 'add', '--work', ids[key], '--kind', 'qa_verified', '--file', `${root}verify-${key}.md`, '--revision', sha], at(when));
};
verify('template', sha549, daysAgo(7));
verify('settings', sha555, daysAgo(1.5));
verify('faq', sha87, daysAgo(2.5));
loom(['release', 'record', '--tag', 'app=rel-v0.3.21'], at(daysAgo(6)));
loom(['release', 'record', '--tag', 'app=rel-v0.3.22'], at(daysAgo(1)));
// LOOM-645: a docs item the owner accepted as done by hand: its card says so, with the reason.
loom(['work', 'move', ids.runbook, 'done', '--accept', '--reason', 'the runbook moved to the ops wiki'], at(daysAgo(0.5)));

loom(['evidence', 'add', '--work', ids.alerts, '--kind', 'test', '--proof', '1', '--ref', `${u560}/checks`],
  { LOOM_SESSION: S.loom, LOOM_AGENT: 'agent-builder-1', ...at(minsAgo(15)) });
loom(['comment', ids.alerts, '-m', 'Reuse the template from #9001, not a new one. The 3-day reminder copies the billing contact.'], at(minsAgo(55)));
loom(['comment', ids.alerts, '-m', 'Boundary fixed (`<=` at midnight UTC) and covered by `window_test.rs`. Waiting on the copy approval before merge.'],
  { LOOM_SESSION: S.loom, LOOM_AGENT: 'agent-builder-1', ...at(minsAgo(12)) });
loom(['comment', ids.alerts, '--github', '-m', 'Copy approval is the last step; merging right after.'], at(minsAgo(6)));
loom(['comment', ids.navbar, '-m', 'Two rows on tablets, a sheet on phones. Keep the CTA visible at half width.'], at(minsAgo(65)));
loom(['comment', ids.retry, '-m', 'The fake SMTP server needs a 451 script; the last run hung on it.'], { LOOM_SESSION: S.cm, ...at(minsAgo(170)) });

// Handoffs, area claims, messages between sessions and a release lease: what keeps sessions coordinated.
const note = (key, md, sid, when) => {
  writeFileSync(`${root}handoff-${key}.md`, md);
  loom(['work', 'handoff', ids[key], '--set', `${root}handoff-${key}.md`], { LOOM_SESSION: sid, ...at(when) });
};
note('alerts', `**Where:** PR #9003 approved by Cy; CI e2e still running. Only the copy approval (D-1) is left.\n\n**Next:** once D-1 is answered, \`scripts/merge-when-green.sh acme/acme-app 9003\`.\n\n**Gotchas:** the 3-day reminder copies the billing contact; QA SMTP takes ~2 min.\n\n**Resume:** worktree \`.worktrees/app-${lower('alerts')}\`, branch \`${lower('alerts')}-expiry-alerts\`, \`loom work show ${ids.alerts} --brief\`.\n`, S.loom, minsAgo(14));
note('navbar', `**Where:** two-row layout built; waiting on the owner's pick (D-2).\n\n**Next:** apply the chosen layout, screenshots on the PR.\n`, S.landing, minsAgo(28));
note('retry', `**Where:** the retry test hangs: the fake SMTP server never answers 451.\n\n**Next:** script a 451 in \`tests/fake_smtp.rs\`, then rerun \`cargo test -p notifier retry\` under \`loom lock run heavy --\`.\n`, S.cm, minsAgo(160));
loom(['session', 'claim', 'repo:acme-landing'], { LOOM_SESSION: S.landing, ...at(minsAgo(68)) });
loom(['session', 'claim', 'repo:cm', 'src/billing/**'], { LOOM_SESSION: S.cm, ...at(minsAgo(190)) });
loom(['session', 'claim', 'repo:engineering', 'loom/**'], { LOOM_SESSION: S.loom, ...at(minsAgo(230)) });
loom(['room', 'say', '--to', 'loom builder', 'I am rebasing landing on main; hold any landing pushes for 10 minutes.'], { LOOM_SESSION: S.landing, ...at(minsAgo(18)) });
loom(['room', 'say', '--to', 'all', 'Cutting cm rel-v0.1.21 now: no cm merges until I say done.'], { LOOM_SESSION: S.cm, ...at(minsAgo(8)) });
loom(['room', 'say', '--to', S.landing, 'Ship the two-row navbar first; the compact one can wait.'], at(minsAgo(4)));
const lease = spawn(bin, ['lock', 'run', 'release:cert-manager', '--', 'sleep', '86400'], {
  env: env({ LOOM_SESSION: S.cm }),
  stdio: 'ignore',
});

const server = spawn(bin, ['serve', '--demo', '--port', String(apiPort)], { env: env(), stdio: ['ignore', 'pipe', 'inherit'] });
await new Promise((resolve, reject) => {
  server.once('exit', (code) => reject(new Error(`loom serve exited ${code}`)));
  server.stdout.once('data', resolve);
});
const token = readFileSync(`${root}serve.token`, 'utf8').trim();
const target = `http://127.0.0.1:${apiPort}`;
const proxy = {
  target,
  changeOrigin: true,
  configure: (p) =>
    p.on('proxyReq', (req) => {
      req.setHeader('cookie', `loom_token=${token}`);
      if (req.method !== 'GET' && req.method !== 'HEAD') req.setHeader('origin', target);
    }),
};
const vite = await createServer({
  root: web,
  configFile: `${web}vite.config.ts`,
  server: { port: webPort, strictPort: true, host: 'localhost', proxy: { '/api': proxy } },
});
await vite.listen();
console.log(`loom demo: http://localhost:${webPort} (demo data; API ${target}; data in ${root})`);
const stop = () => {
  lease.kill('SIGTERM');
  server.kill();
  void vite.close().then(() => process.exit(0));
};
process.on('SIGINT', stop);
process.on('SIGTERM', stop);
