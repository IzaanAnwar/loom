import type { Event, Run } from './types';
import { clockTime } from './format';
import { decisionPath, runPath, workPath } from './router.svelte';

/** Events in the order they happened: by time, then by seq for the same instant. */
export function chronological(events: Event[]): Event[] {
  return [...events].sort(byTime);
}

export function byTime(a: Event, b: Event): number {
  return a.ts < b.ts ? -1 : a.ts > b.ts ? 1 : a.seq - b.seq;
}

/** Where an event line leads: its decision, else its run, else its item. */
export function eventHref(e: Event): string | null {
  if (e.decision_id) return decisionPath(e.decision_id);
  if (e.run_id && (e.type.startsWith('run.') || e.actor_id.startsWith('agent:'))) return runPath(e.run_id);
  if (e.work_id) return workPath(e.work_id);
  if (e.run_id) return runPath(e.run_id);
  return null;
}

export type EventKind = 'run' | 'decision' | 'work' | 'evidence' | 'pr' | 'shell' | 'file' | 'git' | 'other';

export function eventKind(type: string): EventKind {
  if (type === 'tool.bash' || type === 'test.ran') return 'shell';
  if (type === 'file.changed') return 'file';
  if (type.startsWith('git.') || type === 'worktree.added') return 'git';
  const prefix = type.split('.')[0];
  if (['run', 'decision', 'work', 'evidence', 'pr'].includes(prefix)) return prefix as EventKind;
  return 'other';
}

/** 16px stroke icons, one per event kind. */
export const KIND_ICON: Record<EventKind, string> = {
  run: 'M5 3.5l7 4.5-7 4.5z',
  decision: 'M3 3.5h10v7H7l-3 2.5v-2.5H3z',
  work: 'M3.5 2.5h9v11h-9zM6 5.5h4M6 8h4M6 10.5h2',
  evidence: 'M3 8.5l3 3 7-7',
  pr: 'M5 3v10M5 5a2 2 0 1 0 0-.01M11 13V7c0-1.5-1-2.5-2.5-2.5H7M11 13a2 2 0 1 0 0-.01',
  shell: 'M3 4.5l3 3-3 3M7.5 11.5h5',
  file: 'M4 2.5h5l3 3v8H4zM9 2.5v3h3',
  git: 'M8 2.5v11M8 8a2 2 0 1 0 0-.01',
  other: 'M8 7.5v.01',
};

const SESSION_END: Record<string, string> = {
  clear: 'the session was cleared',
  logout: 'the account logged out',
  prompt_input_exit: 'the session was closed',
  other: 'the session ended',
};

export type Ending = { tone: 'ok' | 'critical' | 'warning' | 'quiet'; title: string; detail: string | null };

const str = (v: unknown) => (typeof v === 'string' && v ? v : null);

/** Why a run stopped, in plain words; null while it is still going. */
export function ending(run: Run, events: Event[]): Ending | null {
  const last = (type: string) => [...events].reverse().find((e) => e.type === type);
  switch (run.exec_state) {
    case 'completed':
      return { tone: 'ok', title: 'Completed', detail: run.summary };
    case 'failed':
      return { tone: 'critical', title: 'Failed', detail: run.summary };
    case 'killed':
      return { tone: 'quiet', title: 'Killed', detail: run.summary ?? 'Stopped before it finished.' };
    case 'stalled': {
      const err = last('run.error');
      const message = str(err?.data.message);
      if ((err?.data.kind ?? run.end_reason) === 'usage_limit') {
        const resets = str(err?.data.resets_at);
        return {
          tone: 'warning',
          title: resets ? `Usage limit, resets ${clockTime(resets)}` : 'Usage limit',
          detail: message,
        };
      }
      return { tone: 'warning', title: 'API error', detail: message };
    }
    case 'lost': {
      return { tone: 'critical', title: 'Lost', detail: `No activity since ${clockTime(run.last_seen_at)} (${run.end_reason ?? 'no heartbeat'}).` };
    }
    case 'interrupted': {
      const why = run.end_reason?.replace(/^session ended: /, '') ?? 'other';
      return { tone: 'warning', title: 'Interrupted', detail: `Stopped because ${SESSION_END[why] ?? `the session ended (${why})`}.` };
    }
    default:
      return null;
  }
}

/** The shell command that resumes a run in a new session. */
export const resumeCommand = (runId: string) => `loom run resume ${runId}`;
