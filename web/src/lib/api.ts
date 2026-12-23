import type {
  AgentRow,
  DecisionView,
  ReleasesView,
  RunView,
  Board,
  Comment,
  Decision,
  Event,
  Work,
  WorkCreate,
  WorkCreated,
  WorkEdit,
  WorkState,
  WorkView,
  ApiErrorBody,
  Confirmation,
  ClaimKind,
  Home,
  IssueLink,
  Session,
} from './types';
import type { ChatView, Coord, SearchLogStats, SearchPreview, SearchResults, SearchRow, ReviewProfile, Settings, CapacityView, CapacityPool, Today } from './types';
import type { Now, NowCard, SessionCard, Rule, RuntimeSetting, Channel, StreamPage, MessageView, Pr, LivePlan, EpicRow, PlanReport } from './types';
import type { BurnUp, Digest, DocView, DocsRecent, FlowView, PerfSnapshot, WhyView } from './types';
import type { DeskPage, DeskThread, ItemStatus, OwnerRoom, RenderedText, Uploaded, TeammateSend, OpenedSecret } from './types';
import type { Train, Conflict, Decomposition, Directory, Feed, Handoff, Horizon, Insights, FlowProgress, Team, Learning, Mistake, Mistakes, Overview, Planned, Roadmap, Room, SavedView, SessionView, Sent, RoomFound, ThreadSummary, RoomThread, RoomDigest, Pin, PinKind, Artefact, TaskView } from './types';

export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(path, {
    method,
    headers: body === undefined ? {} : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!res.ok) {
    let message = `${res.status} ${res.statusText}`;
    try {
      message = ((await res.json()) as ApiErrorBody).error.message;
    } catch {
      // not an ErrorBody
    }
    throw new ApiError(message, res.status);
  }
  return (await res.json()) as T;
}

const enc = encodeURIComponent;

export const api = {
  epicRows: () => call<EpicRow[]>('GET', '/api/epics'),
  epicRow: (id: string) => call<EpicRow | null>('GET', `/api/epics/${enc(id)}`),
  pageView: (page: string) => call<{ counted: boolean }>('POST', '/api/views', { page }),
  livePlan: (id: string) => call<LivePlan | null>('GET', `/api/plans/${enc(id)}`),
  planReport: (id: string) => call<PlanReport>('GET', `/api/plans/${enc(id)}/report`),
  recordPlanReport: (id: string) => call<PlanReport>('POST', `/api/plans/${enc(id)}/report`),
  doc: (path: string) => call<DocView>('GET', `/api/docs/view?path=${enc(path)}`),
  docsRecent: () => call<DocsRecent>('GET', '/api/docs/recent'),
  search: (q: string, limit = 20, signal?: AbortSignal) =>
    fetch(`/api/search?q=${enc(q)}&limit=${limit}`, { signal }).then(async (r) => {
      if (!r.ok) throw new ApiError(`${r.status} ${r.statusText}`, r.status);
      return (await r.json()) as SearchResults;
    }),
  searchChat: (session: string, at: number) =>
    call<ChatView>('GET', `/api/search/chat?session=${enc(session)}&at=${at}`),
  searchPreview: (id: string) => call<SearchPreview>('GET', `/api/search/preview?id=${enc(id)}`),
  searchRecent: () => call<SearchRow[]>('GET', '/api/search/recent'),
  searchRelated: (id: string) => call<SearchRow[]>('GET', `/api/search/related?id=${enc(id)}`),
  searchLog: (body: { q: string; results: number; clicked_rank: number | null; ms_to_click: number | null }) =>
    call<{ logged: boolean }>('POST', '/api/search/log', body),
  searchStats: () => call<SearchLogStats>('GET', '/api/search/stats'),
  searchLogClear: () => call<{ cleared: number }>('DELETE', '/api/search/log'),
  searchMark: (q: string, id: string) => call<{ case: string; key: string }>('POST', '/api/search/mark', { q, id }),
  board: (doneSince?: string | null) =>
    call<Board>('GET', doneSince ? `/api/board?done_since=${enc(doneSince)}` : '/api/board'),
  agents: () => call<AgentRow[]>('GET', '/api/agents'),
  home: () => call<Home>('GET', '/api/home'),
  coord: () => call<Coord>('GET', '/api/coord'),
  review: () => call<ReviewProfile[]>('GET', '/api/review'),
  settings: () => call<Settings>('GET', '/api/settings'),
  perf: () => call<PerfSnapshot>('GET', '/api/perf'),
  digest: () => call<Digest>('GET', '/api/digest'),
  burnUp: (id: string) => call<BurnUp>('GET', `/api/plans/${enc(id)}/burnup`),
  flow: (weeks = 12) => call<FlowView>('GET', `/api/flow?weeks=${weeks}`),
  setCapacity: (body: { builders?: number; clear_builders?: boolean; heavy?: number; pool?: { name: string } & CapacityPool; remove_pool?: string; why?: string }) =>
    call<CapacityView>('POST', '/api/capacity', body),
  setReview: (repo: string, body_md: string, why: string) => call<ReviewProfile>('PUT', `/api/review/${enc(repo)}`, { body_md, why }),
  syncNow: () => fetch('/api/sync', { method: 'POST' }).then((r) => {
    if (!r.ok) throw new ApiError(`${r.status} ${r.statusText}`, r.status);
  }),
  linkPr: (id: string, pr: string) => call<Pr>('POST', `/api/work/${enc(id)}/prs/link`, { pr }),
  dismissPr: (id: string, pr: string) => call<Pr>('POST', `/api/work/${enc(id)}/prs/dismiss`, { pr }),
  linkIssue: (id: string, issue: string) => call<IssueLink>('POST', `/api/work/${enc(id)}/issues`, { issue }),
  unlinkIssue: (id: string, issue: string) => call<{ unlinked: boolean }>('POST', `/api/work/${enc(id)}/issues/unlink`, { issue }),
  releaseClaim: (kind: ClaimKind, target: string) => call<{ released: boolean }>('POST', '/api/claims/release', { kind, target }),
  nameSession: (id: string, name: string) => call<Session>('POST', `/api/sessions/${enc(id)}/name`, { name }),
  run: (id: string) => call<RunView>('GET', `/api/runs/${enc(id)}`),
  decision: (id: string) => call<DecisionView>('GET', `/api/decisions/${enc(id)}`),
  releases: () => call<ReleasesView>('GET', '/api/releases'),
  work: (id: string) => call<WorkView>('GET', `/api/work/${enc(id)}`),
  why: (id: string) => call<WhyView>('GET', `/api/work/${enc(id)}/why`),
  events: (after: number, limit = 200) => call<Event[]>('GET', `/api/events?after=${after}&limit=${limit}`),
  feed: (filter: Record<string, string | number | undefined>) => {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(filter)) if (v !== undefined && v !== '') q.set(k, String(v));
    return call<Feed>('GET', `/api/feed?${q}`);
  },
  progress: (weeks = 8) => call<FlowProgress>('GET', `/api/progress?weeks=${weeks}`),
  team: () => call<Team>('GET', '/api/team'),
  teammateSends: () => call<TeammateSend[]>('GET', '/api/team/sealed'),
  openSecret: (id: string) => call<OpenedSecret>('POST', `/api/team/sealed/${enc(id)}/open`),
  /** A teammate's file, once: the hub deletes it as it hands it out. */
  openFile: async (id: string): Promise<Blob> => {
    const res = await fetch(`/api/team/sealed/${enc(id)}/open`, { method: 'POST' });
    if (!res.ok) {
      let message = `${res.status} ${res.statusText}`;
      try {
        message = ((await res.json()) as ApiErrorBody).error.message;
      } catch {
        // not an ErrorBody
      }
      throw new ApiError(message, res.status);
    }
    return await res.blob();
  },
  create: (w: WorkCreate) => call<WorkCreated>('POST', '/api/work', w),
  edit: (id: string, e: WorkEdit) => call<Work>('PATCH', `/api/work/${enc(id)}`, e),
  move: (id: string, to: WorkState, why?: { reason?: string; accept?: boolean }) =>
    call<Work>('POST', `/api/work/${enc(id)}/move`, { to, ...why }),
  comment: (id: string, body_md: string, mirror = false) =>
    call<Comment>('POST', `/api/work/${enc(id)}/comments`, mirror ? { body_md, mirror } : { body_md }),
  editComment: (id: string, body_md: string) => call<Comment>('PATCH', `/api/comments/${enc(id)}`, { body_md }),
  deleteComment: (id: string) => call<unknown>('DELETE', `/api/comments/${enc(id)}`),
  directory: () => call<Directory>('GET', '/api/directory'),
  room: () => call<Room>('GET', '/api/room'),
  roomPost: (m: {
    to?: string;
    text: string;
    work?: string;
    reply_to?: string;
    kind?: 'fyi' | 'request' | 'handoff';
    by?: string;
    files?: { name: string; sha256: string; ext: string }[];
  }) => call<Sent>('POST', '/api/room/messages', m),
  roomOwner: () => call<OwnerRoom>('GET', '/api/room/owner'),
  roomSeen: (work?: string) => call<{ upto: number }>('POST', '/api/room/owner/seen', work ? { work } : {}),
  roomItems: () => call<ItemStatus[]>('GET', '/api/room/items'),
  roomStatus: (id: string) => call<ItemStatus>('GET', `/api/room/status/${enc(id)}`),
  desk: () => call<DeskThread[]>('GET', '/api/room/desk'),
  deskThread: (id: string, before?: number) =>
    call<DeskPage>('GET', `/api/room/desk/${enc(id)}${before ? `?before=${before}` : ''}`),
  upload: async (file: File): Promise<Uploaded> => {
    const res = await fetch(`/api/room/uploads?name=${enc(file.name)}`, { method: 'POST', body: file });
    if (!res.ok) {
      let message = `${res.status} ${res.statusText}`;
      try {
        message = ((await res.json()) as ApiErrorBody).error.message;
      } catch {
        // not an ErrorBody
      }
      throw new ApiError(message, res.status);
    }
    return (await res.json()) as Uploaded;
  },
  roomMessage: (id: string) => call<MessageView>('GET', `/api/room/messages/${enc(id)}`),
  roomChannels: () => call<Channel[]>('GET', '/api/room/channels'),
  roomStream: (channel: string, before?: number, notices = false) =>
    call<StreamPage>('GET', `/api/room/stream?channel=${enc(channel)}${before ? `&before=${before}` : ''}${notices ? '&notices=true' : ''}`),
  roomRead: (channel: string, upto?: number) => call<{ channel: string; upto: number }>('POST', '/api/room/read', { channel, upto }),
  roomSearch: (q: string, work?: string) =>
    call<RoomFound>('GET', `/api/room/search?q=${enc(q)}${work ? `&work=${enc(work)}` : ''}`),
  roomThreads: (hours = 24 * 7) => call<ThreadSummary[]>('GET', `/api/room/threads?hours=${hours}`),
  roomThread: (id: string) => call<RoomThread>('GET', `/api/room/threads/${enc(id)}`),
  roomDigest: (hours = 24) => call<RoomDigest>('GET', `/api/room/digest?hours=${hours}`),
  pins: () => call<Pin[]>('GET', '/api/room/pins'),
  addPin: (p: { text: string; kind: PinKind; work?: string }) => call<Pin>('POST', '/api/room/pins', p),
  removePin: (id: string) => call<Pin>('POST', `/api/room/pins/${enc(id)}/remove`),
  artefacts: (work?: string) => call<Artefact[]>('GET', work ? `/api/artefacts?work=${enc(work)}` : '/api/artefacts'),
  learning: () => call<Learning>('GET', '/api/learning'),
  mistakes: (filter: Record<string, string>) => call<Mistakes>('GET', `/api/mistakes?${new URLSearchParams(filter)}`),
  noteMistake: (id: string, note: { text?: string; detected_by?: string; fix?: string; impact?: string }) =>
    call<Mistake>('POST', `/api/mistakes/${enc(id)}/notes`, note),
  views: () => call<SavedView[]>('GET', '/api/views'),
  saveViews: (v: SavedView[]) => call<SavedView[]>('PUT', '/api/views', v),
  insights: (window = '90d') => call<Insights>('GET', `/api/insights?window=${enc(window)}`),
  task: (id: string) => call<TaskView>('GET', `/api/decisions/${enc(id)}/task`),
  answer: (id: string, answer: string) => call<Decision>('POST', `/api/decisions/${enc(id)}/answer`, { answer }),
  supersede: (id: string, answer: string, reason: string) =>
    call<Decision>('POST', `/api/decisions/${enc(id)}/supersede`, { answer, reason }),
  conflicts: () => call<Conflict[]>('GET', '/api/decisions/conflicts'),
  train: (repo?: string) => call<Train>('GET', repo ? `/api/train?repo=${enc(repo)}` : '/api/train'),
  done: (id: string) => call<Decision>('POST', `/api/decisions/${enc(id)}/done`),
  drop: (id: string) => call<Decision>('POST', `/api/decisions/${enc(id)}/drop`),
  planned: () => call<Planned>('GET', '/api/planned'),
  roadmap: () => call<Roadmap>('GET', '/api/roadmap'),
  overview: () => call<Overview>('GET', '/api/overview'),
  today: () => call<Today>('GET', '/api/today'),
  now: () => call<Now>('GET', '/api/now'),
  /** LOOM-645: one ask as every page shows it. */
  card: (id: string) => call<NowCard>('GET', `/api/decisions/${enc(id)}/card`),
  /** LOOM-645: "Explain more": the asker is asked to reword it plainly; it stays open. */
  explain: (id: string, note?: string) => call<Decision>('POST', `/api/decisions/${enc(id)}/explain`, note ? { note } : {}),
  presence: (awayFor: string | null) => call<Now>('POST', '/api/now/presence', awayFor ? { away_for: awayFor } : {}),
  cards: () => call<SessionCard[]>('GET', '/api/cards'),
  rules: () => call<Rule[]>('GET', '/api/rules'),
  addRule: (body: { text: string; source: string; scope?: string; when_words?: string[]; answer?: string }) =>
    call<Rule>('POST', '/api/rules', body),
  confirmRule: (id: string) => call<Rule>('POST', `/api/rules/${enc(id)}/confirm`),
  retireRule: (id: string, why: string) => call<Rule>('POST', `/api/rules/${enc(id)}/retire`, { why }),
  runtimeSettings: () => call<RuntimeSetting[]>('GET', '/api/settings/runtime'),
  setSetting: (key: string, value: string | null, why?: string, confirmed?: Confirmation) =>
    call<RuntimeSetting>('POST', `/api/settings/runtime/${enc(key)}`, { value, why, confirmed }),
  /** What the owner must confirm before saving `value` for `key` (who merges: its exact repos), sent back with the
   * save; null for a setting that needs none. */
  settingConfirmation: (key: string, value: string | null) =>
    call<Confirmation | null>('POST', `/api/settings/runtime/${enc(key)}/confirmation`, { value }),
  seenPlan: (seq: number) => call<{ seen_seq: number }>('POST', '/api/roadmap/seen', { seq }),
  approvePlan: (id: string, decision: string) => call<Decomposition>('POST', `/api/work/${enc(id)}/decompose`, { decision }),
  plan: (id: string, horizon: Horizon, rank?: number) =>
    call<Work>('POST', `/api/work/${enc(id)}/plan`, rank === undefined ? { horizon } : { horizon, rank }),
  parkIssues: (refs: string[] = []) => call<{ parked: string[] }>('POST', '/api/planned/issues/park', { refs }),
  planIssue: (issue: string, horizon?: Horizon) => call<WorkCreated>('POST', '/api/planned/issues', horizon ? { issue, horizon } : { issue }),
  handoffs: (id: string) => call<Handoff[]>('GET', `/api/work/${enc(id)}/handoff`),
  setHandoff: (id: string, body_md: string) => call<Handoff>('PUT', `/api/work/${enc(id)}/handoff`, { body_md }),
  session: (id: string) => call<SessionView>('GET', `/api/sessions/${enc(id)}`),
  message: (id: string, text: string) => call<{ id: string; to: string; recipients: string[] }>('POST', `/api/sessions/${enc(id)}/messages`, { text }),
  releaseArea: (repo: string, glob?: string) => call<{ released: boolean }>('POST', '/api/areas/release', glob ? { repo, glob } : { repo }),
  preview: (body_md: string) => call<{ html: string }>('POST', '/api/preview', { body_md }),
  render: (items: { text: string; cut?: number }[]) => call<RenderedText[]>('POST', '/api/render', { items }),
};
