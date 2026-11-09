import type { Event, ExecState } from './types';
import { demo } from './demo.svelte';

const WORDS: Record<string, string> = {
  in_progress: 'In progress',
  in_review: 'In review',
  awaiting_owner: 'Awaiting owner',
  changes_requested: 'Changes requested',
  qa_verified: 'QA verified',
  qa_deploy: 'QA deploy',
  review_owner: 'Owner reviews',
};

/** Enums as words: "in_progress" → "In progress". */
export function human(s: string | null | undefined): string {
  if (!s) return '';
  if (WORDS[s]) return WORDS[s];
  const t = s.replaceAll('_', ' ').replaceAll('.', ' ');
  return t.charAt(0).toUpperCase() + t.slice(1);
}

export function lower(s: string | null | undefined): string {
  return human(s).toLowerCase();
}

export function ago(ts: string | null | undefined, now: number): string {
  if (!ts) return '';
  const s = Math.max(0, Math.round((now - Date.parse(ts)) / 1000));
  if (s < 60) return '<1m';
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}

/** "2m ago", "just now". */
export function agoText(ts: string, now: number): string {
  const t = ago(ts, now);
  return t === '<1m' ? 'just now' : `${t} ago`;
}

/** GitHub data older than this is flagged stale: the sync runs every minute or so when it runs at all. */
export const GH_STALE_MS = 10 * 60_000;

/** "synced 40s ago", "synced 3m ago"; seconds count here, since freshness is the point. */
export function syncedText(ts: string, now: number): string {
  const s = Math.max(0, Math.round((now - Date.parse(ts)) / 1000));
  return `data ${s < 60 ? `${s}s` : ago(ts, now)} old`;
}

export function clockTime(ts: string): string {
  const d = new Date(ts);
  return d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false });
}

export function shortRun(id: string | null | undefined): string {
  return id ? `R…${id.slice(-4)}` : '';
}

export function tokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n >= 10_000_000 ? 0 : 1)}M`;
  return n >= 1000 ? `${(n / 1000).toFixed(n >= 100_000 ? 0 : 1)}k` : String(n);
}

export type Tone = 'critical' | 'warning' | 'active' | 'ok' | 'quiet';

export function execTone(s: ExecState | null | undefined): Tone {
  switch (s) {
    case 'lost':
    case 'failed':
      return 'critical';
    case 'stalled':
    case 'interrupted':
    case 'awaiting_owner':
      return 'warning';
    case 'running':
    case 'validating':
      return 'active';
    case 'completed':
      return 'ok';
    default:
      return 'quiet';
  }
}

/** Tool calls, bookkeeping and heartbeats: the activity rail hides them unless "All" is on. Stage changes are
 *  the item moves; the older state axis they also move stays out, so a move reads once. */
export const NOISY = new Set([
  'tool.bash',
  'file.changed',
  'test.ran',
  'run.usage',
  'run.revived',
  'work.state_changed',
  'lock.acquired',
  'lock.released',
  'lock.reclaimed',
  'claim.set',
  'claim.released',
  'hold.set',
  'hold.released',
  'msg.received',
  'job.started',
  'job.ended',
  'session.process',
  'instructions.loaded',
  'instructions.read',
  'skill.invoked',
  'pr.updated',
]);

/** Events that change no card, so the board is not refetched for them (a run's tail still is). */
export const CARD_NEUTRAL = new Set([
  'tool.bash',
  'file.changed',
  'run.usage',
  'work.state_changed',
  'test.ran',
  'lock.acquired',
  'lock.released',
  'claim.set',
  'claim.released',
  'hold.set',
  'hold.released',
  'overlap.found',
  'msg.received',
  'git.commit',
  'git.push',
  'worktree.added',
]);

const STAGE_WORDS: Record<string, string> = {
  planned: 'planned',
  building: 'building',
  in_pr: 'in PR',
  merged: 'merged',
  on_qa: 'on QA',
  qa_verified: 'QA verified',
  in_prod: 'in prod',
  cancelled: 'cancelled',
};
const stageWord = (v: unknown) => STAGE_WORDS[typeof v === 'string' ? v : ''] ?? String(v ?? '');

const str = (v: unknown) => (typeof v === 'string' ? v : v == null ? '' : JSON.stringify(v));

const FIELD_WORDS: Record<string, string> = {
  body_md: 'body',
  accountable_id: 'owner',
  parent_id: 'parent',
  blocked_by: 'blockers',
  add_proofs: 'proofs',
};

function fieldList(v: unknown): string {
  const fields = Array.isArray(v) ? (v as string[]).map((f) => FIELD_WORDS[f] ?? f.replaceAll('_', ' ')) : [];
  if (!fields.length) return 'edited';
  const last = fields.pop();
  return `${fields.length ? `${fields.join(', ')} and ${last}` : last} edited`;
}

/** Who did it, in words, marked when an agent acted for the owner under full access. */
export function actorName(e: Event, runKinds?: ReadonlyMap<string, string>): string {
  const who = baseActorName(e, runKinds);
  return e.data?.grant && e.actor_id.startsWith('agent:') ? `${who} (full access)` : who;
}

/** The run's kind for agents, the person otherwise. */
function baseActorName(e: Event, runKinds?: ReadonlyMap<string, string>): string {
  const kind = (e.run_id && runKinds?.get(e.run_id)) || (e.type === 'run.started' ? str(e.data?.kind) : '');
  if (kind) return kind === 'session' ? 'main agent' : kind;
  if (e.actor_id === 'agent:main') return 'main agent';
  if (e.actor_id.startsWith('agent:')) return e.actor_id.slice(6);
  if (e.actor_id.startsWith('service:')) return 'an agent';
  return e.actor_id;
}

/** What happened, without who; `describe` puts the two together. */
/** What a shell command was for, in plain words: the command text itself is noise and can leak paths. */
function commandWords(cmd: string): string {
  const words = cmd
    .split(/&&|\|\||;|\|/)
    .map((p) => p.trim().replace(/^(export|cd)\s+\S+\s*/, '').split(/\s+/))
    .filter((w) => w[0] && !/^(cd|export|echo|true|sleep)$/.test(w[0]));
  const [prog, sub] = words.at(-1) ?? [];
  if (!prog) return 'ran a shell command';
  if (prog === 'loom') return `used loom${sub ? ` ${sub}` : ''}`;
  if (prog === 'git') return sub === 'push' ? 'pushed' : sub === 'commit' ? 'committed' : 'used git';
  if (prog === 'gh') return sub === 'pr' ? 'worked on a PR' : 'read GitHub';
  if (/^(grep|rg|sed|cat|head|tail|ls|find|wc|awk|less|diff)$/.test(prog)) return 'read code';
  if (/^(cargo|mvn|mvnw|pnpm|npm|npx|make|go|node|python3?)$/.test(prog)) {
    return /test|check|verify|e2e|lint/.test(words.at(-1)?.slice(1).join(' ') ?? '') ? 'ran checks' : 'built or ran code';
  }
  if (/^(sqlite3|psql|kubectl|az|curl)$/.test(prog)) return 'queried a system';
  return 'ran a shell command';
}

/** The run line's "what it is doing": plain words from the event kind, never a raw command. */
export function doing(e: Event): string {
  switch (e.type) {
    case 'tool.bash':
      return commandWords(e.subject ?? '');
    case 'file.changed':
      return 'edited a file';
    case 'test.ran':
      return e.outcome === 'false' || e.outcome === 'fail' ? 'ran tests (failed)' : 'ran tests';
    case 'git.commit':
      return 'committed';
    case 'git.push':
      return `pushed ${e.subject ?? ''}`.trim();
    default:
      return action(e).text;
  }
}

export function action(e: Event): { byActor: boolean; text: string } {
  const d = e.data ?? {};
  const work = e.work_id ?? '';
  const on = work ? ` on ${work}` : '';
  const by = (text: string) => ({ byActor: true, text });
  const plain = (text: string) => ({ byActor: false, text });
  switch (e.type) {
    case 'session.started':
      return plain(`Session started (${str(d.how) || 'startup'})`);
    case 'session.ended':
      return plain(`Session ended${d.reason ? `: ${str(d.reason)}` : ''}`);
    case 'session.orchestrator_claimed':
      return plain('Session took the orchestrator role');
    case 'run.started':
      return by(`started${on}`);
    case 'run.queued':
      return by(`queued${on} (${str(d.limit)} full)`);
    case 'run.refused':
      return plain(`Run refused${on}: ${str(d.limit)} full`);
    case 'run.bound':
      return by(`bound to ${work}`);
    case 'run.check_started':
      return by(`watching ${e.subject ?? 'a check'}`);
    case 'run.check_finished':
      return by(`check finished: ${e.subject ?? ''} ${e.outcome ?? ''}`.trim());
    case 'run.error':
      return by(`stalled${on}: ${lower(str(d.kind))} ${str(d.message)}`.trim());
    case 'run.ended': {
      const how = e.outcome === 'completed' ? 'finished' : e.outcome === 'killed' ? 'was stopped' : (e.outcome ?? 'ended');
      return by(`${how}${on}${d.summary ? `: ${str(d.summary).slice(0, 140)}` : ''}`);
    }
    case 'run.lost':
      return by(`went silent${on} (lost)`);
    case 'run.revived':
      return by(`active again${on}`);
    case 'run.resumed':
      return by(`resumed${on}`);
    case 'run.usage': {
      const n = ['tokens_in', 'tokens_out', 'cache_read', 'cache_write'].reduce((sum, k) => sum + Number(d[k] ?? 0), 0);
      return by(d.exact ? `counted ${n} tokens from its transcript` : `used ${n} tokens`);
    }
    case 'capacity.freed':
      return plain('Capacity freed for queued work');
    case 'domain.conflict':
      return plain(`Conflict on ${e.subject}${work ? ` (${work})` : ''}`);
    case 'work.created':
      return plain(`${work} created`);
    case 'work.edited':
      return plain(`${work}: ${fieldList(d.fields)}`);
    case 'work.moved':
      return by(`moved ${work} ${lower(str(d.from))} → ${lower(str(d.to))}`);
    case 'work.state_changed':
      return plain(`${work} ${lower(str(d.from))} → ${lower(str(d.to))}`);
    case 'work.stage_changed':
      return plain(`${work} ${stageWord(d.from)} → ${stageWord(d.to)}`);
    case 'install.recorded':
      return plain(`${work} installed (${str(d.repo).split('/').pop()}@${str(d.sha).slice(0, 7)})`);
    case 'work.blocked':
      return plain(`${work} blocked: ${str(d.reason)}`);
    case 'work.unblocked':
      return plain(`${work} unblocked`);
    case 'work.cancelled':
      return plain(`${work} cancelled: ${str(d.reason)}`);
    case 'work.commented':
      return by(`commented on ${work}`);
    case 'work.decomposed':
      return plain(`${work} split into ${Array.isArray(d.children) ? d.children.length : ''} items`);
    case 'evidence.added':
      return plain(`${work} evidence: ${lower(str(d.kind))} ${d.ok === false ? 'failed' : 'ok'}`);
    case 'decision.asked':
      return by(`asked ${e.decision_id} (${lower(str(d.kind)) || 'decision'})${on}`);
    case 'decision.answered':
      return by(`answered ${e.decision_id}: ${str(d.answer)}`);
    case 'decision.done':
      return by(`closed ${e.decision_id}`);
    case 'decision.dropped':
      return by(`dropped ${e.decision_id}${d.reason ? `: ${str(d.reason)}` : ''}`);
    case 'lock.acquired':
      return by(`took the ${e.subject} lock`);
    case 'lock.released':
      return plain(`${e.subject} lock released`);
    case 'lock.reclaimed':
      return plain(`${e.subject} lock reclaimed from a dead holder`);
    case 'pr.linked':
      return by(`opened ${prName(e.subject)}`);
    case 'pr.opened':
    case 'pr.updated':
    case 'pr.merged':
    case 'pr.closed':
      return plain(`${prName(e.subject)} ${e.type.slice(3)}${work ? ` (${work})` : ''}`);
    case 'pr.reviewed':
      return plain(`${prName(e.subject)} reviewed${d.state ? `: ${lower(str(d.state))}` : ''}${work ? ` (${work})` : ''}`);
    case 'pr.ready':
      return plain(`${prName(e.subject)} ready for review${work ? ` (${work})` : ''}`);
    case 'pr.check_failed':
      return plain(`${prName(e.subject)} check failed: ${str(d.name)}${work ? ` (${work})` : ''}`);
    case 'deploy.finished':
      return plain(
        `${str(d.workflow)} ${e.outcome === 'ok' ? 'passed' : 'failed'} ${d.branch ? `on ${str(d.branch)}` : 'on a tag'}${work ? ` (${work})` : ''}`,
      );
    case 'sync.failed':
      return plain(`GitHub sync failed: ${str(d.error)}`);
    case 'sync.recovered':
      return plain('GitHub sync recovered');
    case 'issue.linked':
      return by(`linked ${e.subject}${on}`);
    case 'issue.written':
      return plain(`${e.subject}: ${d.closed ? 'closed' : 'commented'} by loom (${str(d.step)})`);
    case 'issue.write_failed':
      return plain(`Couldn't write to ${e.subject}: ${str(d.error)}`);
    case 'claim.set':
      return plain(`Session claimed ${str(d.kind)} ${e.subject ?? ''}`);
    case 'claim.released':
      return plain(`Claim on ${e.subject ?? ''} released`);
    case 'session.named':
      return plain(`Session named "${e.subject ?? ''}"`);
    case 'job.started':
      return by(`started background job ${str(d.command) || (e.subject ?? '')}`);
    case 'job.ended':
      return by(`background job ${e.subject ?? ''} ${str(d.how)}`);
    case 'release.recorded':
      return plain(`Release ${e.subject} recorded`);
    case 'release.verified':
      return plain(`Release ${e.subject} verified`);
    case 'grant.given':
      return by(`gave agents full access${d.until ? ` until ${str(d.until)}` : ''}`);
    case 'grant.revoked':
      return by('revoked agents\' full access');
    case 'grant.used':
      return by(`ran loom ${e.subject ?? ''}`);
    case 'tool.bash':
      return by(`ran ${e.subject ?? ''}${e.outcome && e.outcome !== 'ok' ? ` (${e.outcome})` : ''}`);
    case 'file.changed':
      return by(`edited ${e.subject ?? ''}`);
    case 'git.commit':
      return by(`committed ${e.subject?.slice(0, 8) ?? ''}`);
    case 'git.push':
      return by(`pushed ${e.subject ?? ''}`);
    case 'worktree.added':
      return by(`added worktree ${e.subject ?? ''}`);
    case 'test.ran':
      return by(`ran tests: ${e.outcome ?? ''} ${e.subject ?? ''}`.trim());
    default:
      return plain(`${human(e.type)}${e.subject ? ` ${e.subject}` : ''}${work ? ` (${work})` : ''}`);
  }
}

/** One line per event, in the style "builder started on CER-1". */
export function describe(e: Event, runKinds?: ReadonlyMap<string, string>): string {
  const a = action(e);
  return a.byActor ? `${actorName(e, runKinds)} ${a.text}` : a.text;
}

/** "in review 3h", "in review just now". */
export function inState(state: string, since: string | null, now: number): string {
  if (!since) return lower(state);
  const t = ago(since, now);
  return `${lower(state)} ${t === '<1m' ? 'just now' : t}`;
}

const EXEC_WORDS: Record<ExecState, string> = {
  lost: 'stopped (no reply)',
  failed: 'failed',
  stalled: 'stalled',
  interrupted: 'stopped (session ended)',
  awaiting_owner: 'waiting on you',
  queued: 'queued',
  validating: 'checking',
  running: 'running',
  killed: 'stopped',
  completed: 'done',
};
const EXEC_ORDER = Object.keys(EXEC_WORDS) as ExecState[];

/** "2 agents running", or "3 agents: 1 lost · 2 running". */
export function execText(counts: Partial<Record<ExecState, number>>): string {
  const present = EXEC_ORDER.filter((s) => counts[s]);
  const total = present.reduce((n, s) => n + (counts[s] ?? 0), 0);
  const agents = `${total} ${total === 1 ? 'agent' : 'agents'}`;
  if (present.length === 1) return `${agents} ${EXEC_WORDS[present[0]]}`;
  return `${agents}: ${present.map((s) => `${counts[s]} ${EXEC_WORDS[s]}`).join(' · ')}`;
}

export function prName(url: string | null | undefined): string {
  const m = url?.match(/github\.com\/[^/]+\/([^/]+)\/pull\/(\d+)/);
  return m ? `${m[1]}#${m[2]}` : (url ?? 'PR');
}

/** An http(s) link, or none; on demo data none to GitHub, where the demo's repo names are real. */
export function safeUrl(url: string | null | undefined): string | undefined {
  if (!url || !/^https?:\/\//i.test(url)) return undefined;
  return demo.on && /^https?:\/\/([^/]*\.)?github\.com\//i.test(url) ? undefined : url;
}
