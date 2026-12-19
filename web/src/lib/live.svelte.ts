import { SvelteMap, SvelteSet } from 'svelte/reactivity';
import { ApiError, api } from './api';
import { changesAgents, changesBoard, changesHome } from './refetch';
import { throttle } from './throttle';
import { demo } from './demo.svelte';
import { openStream } from './stream';
import type { Directory } from './types';
import { WORK_STATES, type AgentRow, type Board, type Home, type Event, type RunNode, type WorkCard, type WorkEdit, type WorkState, type WorkView } from './types';

const BOARD_EVERY_MS = 500;
const DETAIL_EVERY_MS = 300;
/** Busy sessions send several events a second; what they change on these reads can wait this long (LOOM-566). */
const AGENTS_EVERY_MS = 2000;
const HOME_EVERY_MS = 2000;
/** Data ages, the machine strip and sync health change without events; the home re-reads on this beat. */
const HOME_POLL_MS = 30_000;
/** A first load that failed is tried again this often. */
const START_RETRY_MS = 5_000;

function kinds(nodes: RunNode[], into: Map<string, string>) {
  for (const n of nodes) {
    into.set(n.id, n.kind);
    kinds(n.children, into);
  }
}

function runIds(nodes: RunNode[], into: Set<string>) {
  for (const n of nodes) {
    into.add(n.id);
    runIds(n.children, into);
  }
}


/** This tab's build: the hashed entry script its page loaded. A dev server (no hash) never asks for a reload. */
const OWN_BUILD =
  (typeof document !== 'undefined' && document.querySelector('script[type="module"][src]')?.getAttribute('src')) || '';

function newerBuild(served: string | undefined): boolean {
  return !!served && OWN_BUILD.startsWith('/assets/') && served.startsWith('/assets/') && served !== OWN_BUILD;
}

class Live {
  board = $state<Board | null>(null);
  connected = $state(false);
  loadError = $state<string | null>(null);
  signedOut = $state(false);
  /** null: the server's default window for Done (14 days); a timestamp shows older done items too. */
  doneSince = $state<string | null>(null);
  toasts = $state<{ id: number; text: string; tone: 'error' | 'info' }[]>([]);
  agents = $state<AgentRow[]>([]);
  /** Needs me, live now, up next, sync health and the machine strip (`/api/home`). */
  home = $state<Home | null>(null);
  homeError = $state<string | null>(null);
  /** The server serves a newer board than this tab runs (LOOM-503): offer a reload. */
  updated = $state(false);
  /** Run id to its kind, so event lines can say "builder" instead of a run id. */
  runKinds = new SvelteMap<string, string>();
  expanded = new SvelteSet<string>();
  details = new SvelteMap<string, WorkView>();
  /** Why an item's detail could not load (an unknown id, a server error), by id. */
  detailErrors = new SvelteMap<string, string>();
  focusId = $state<string | null>(null);
  /** The newest event from the stream; detail pages refresh when it concerns them. */
  lastEvent = $state<Event | null>(null);
  /** Work items shown on a page, kept fresh like an expanded card. */
  watching = new SvelteSet<string>();
  /** The item open in the editor drawer; kept fresh like an expanded card. */
  drawerId = $state<string | null>(null);
  /** Who "me" is, the people and the sessions (`/api/directory`); null until it loads or if it can't. */
  directory = $state<Directory | null>(null);

  #dragging = false;
  #moving = 0;
  #stale = false;
  #toastSeq = 0;
  #runsOf = new Map<string, Set<string>>();
  #boardReq = 0;
  #detailReq = new Map<string, number>();
  #detailLater = new Map<string, () => void>();
  #boardLater = throttle(() => void this.refresh(), BOARD_EVERY_MS);
  #agentsReq = 0;
  #agentsLater = throttle(() => void this.loadAgents(), AGENTS_EVERY_MS);
  #homeReq = 0;
  #homeLater = throttle(() => void this.loadHome(), HOME_EVERY_MS);

  #started: Promise<void> | undefined;

  /** Starts once for the whole app; every view awaits the same load. */
  start(): Promise<void> {
    this.#started ??= this.#start();
    return this.#started;
  }

  async #start() {
    try {
      // All four at once, as the page's own reads go: the server reads them side by side (LOOM-566).
      void api
        .directory()
        .then((d) => (this.directory = d))
        .catch(() => (this.directory = null));
      const [board] = await Promise.all([api.board(this.doneSince), this.loadAgents(), this.loadHome()]);
      this.board = board;
      setInterval(() => void this.loadHome(), HOME_POLL_MS);
      openStream(board.seq, {
        onEvent: (e) => this.#onEvent(e),
        onState: (up, resumed) => {
          this.connected = up;
          if (up && resumed) this.refresh();
        },
        onSignedOut: () => (this.signedOut = true),
      });
      // The agents and home reads may predate the board's seq, and the stream replays only after it: read both once
      // more, now that the stream covers everything later (LOOM-566 review: home waited up to its 30 s poll).
      void this.loadAgents();
      void this.loadHome();
    } catch (e) {
      this.#failed(e);
      // LOOM-611: a first load that failed (the server restarting after an install) left the tab with no stream and
      // no poll, so nothing it showed ever changed again; it tries again until it is in.
      if (!this.signedOut) {
        this.#started = undefined;
        setTimeout(() => void this.start(), START_RETRY_MS);
      }
    }
  }

  #failed(e: unknown) {
    if (e instanceof ApiError && e.status === 401) this.signedOut = true;
    else this.loadError = (e as Error).message;
  }

  cards(): WorkCard[] {
    return this.board?.columns.flatMap((c) => c.cards) ?? [];
  }

  async loadHome() {
    const req = ++this.#homeReq;
    try {
      const home = await api.home();
      if (req !== this.#homeReq) return;
      this.home = home;
      demo.on = home.demo === true;
      this.updated = newerBuild(home.build);
      this.homeError = null;
      for (const lane of home.live.sessions) for (const r of lane.runs) this.runKinds.set(r.id, r.kind);
    } catch (e) {
      if (req !== this.#homeReq) return;
      if (e instanceof ApiError && e.status === 401) this.signedOut = true;
      else this.homeError = (e as Error).message;
    }
  }

  async loadAgents() {
    const req = ++this.#agentsReq;
    try {
      const rows = await api.agents();
      if (req !== this.#agentsReq) return;
      for (const r of rows) this.runKinds.set(r.id, r.kind);
      this.agents = rows;
    } catch (e) {
      this.#failed(e);
    }
  }

  #onEvent(e: Event) {
    if (e.type === 'run.started' && e.run_id && typeof e.data.kind === 'string') this.runKinds.set(e.run_id, e.data.kind);
    // Only what the event can change is read again: a tool call never changes the board (`refetch.ts`).
    if (changesAgents(e)) this.#agentsLater();
    if (changesHome(e.type)) this.#homeLater();
    if (changesBoard(e.type)) this.#boardLater();
    this.lastEvent = e;
    const watched = [...this.expanded, ...this.watching, ...(this.drawerId ? [this.drawerId] : [])].filter(
      (id, i, all) => all.indexOf(id) === i,
    );
    for (const id of watched) {
      if (e.work_id === id || (e.run_id && this.#runsOf.get(id)?.has(e.run_id))) this.#detailSoon(id);
    }
  }

  #detailSoon(id: string) {
    let later = this.#detailLater.get(id);
    if (!later) {
      later = throttle(() => void this.loadDetail(id), DETAIL_EVERY_MS);
      this.#detailLater.set(id, later);
    }
    later();
  }

  async refresh() {
    if (this.#dragging || this.#moving) {
      this.#stale = true;
      return;
    }
    const req = ++this.#boardReq;
    try {
      const board = await api.board(this.doneSince);
      if (req !== this.#boardReq) return;
      if (!this.#dragging && !this.#moving) this.board = board;
      else this.#stale = true;
      this.loadError = null;
    } catch (e) {
      this.#failed(e);
    }
  }

  showAllDone(all: boolean) {
    this.doneSince = all ? '1970-01-01T00:00:00Z' : null;
    void this.refresh();
  }

  dragStarted() {
    this.#dragging = true;
  }

  dragEnded() {
    this.#dragging = false;
    if (this.#stale) {
      this.#stale = false;
      void this.refresh();
    }
  }

  async loadDetail(id: string) {
    const req = (this.#detailReq.get(id) ?? 0) + 1;
    this.#detailReq.set(id, req);
    try {
      const view = await api.work(id);
      if (this.#detailReq.get(id) !== req) return;
      const ids = new Set<string>();
      runIds(view.runs, ids);
      kinds(view.runs, this.runKinds);
      this.#runsOf.set(id, ids);
      this.details.set(id, view);
      this.detailErrors.delete(id);
    } catch (e) {
      if (this.#detailReq.get(id) !== req) return;
      this.detailErrors.set(id, (e as Error).message);
      if (!this.watching.has(id)) this.toast(`${id}: ${(e as Error).message}`);
    }
  }

  toggle(id: string) {
    if (this.expanded.has(id)) {
      this.expanded.delete(id);
    } else {
      this.expanded.add(id);
      void this.loadDetail(id);
    }
  }

  /** Moves the card at once; the server's answer (or refusal) replaces it on the next board read. */
  async move(id: string, to: WorkState) {
    this.#moving++;
    this.#place(id, to);
    try {
      await api.move(id, to);
    } catch (e) {
      this.toast(`Could not move ${id}: ${(e as Error).message}`);
    } finally {
      this.#moving--;
    }
    this.#stale = false;
    await this.refresh();
  }

  #place(id: string, to: WorkState) {
    const board = this.board;
    if (!board) return;
    const from = board.columns.find((c) => c.cards.some((k) => k.id === id));
    const into = board.columns.find((c) => c.state === to);
    const card = from?.cards.find((k) => k.id === id);
    if (!from || !into || !card || from === into) return;
    from.cards = from.cards.filter((k) => k.id !== id);
    const stage = ({ backlog: 'planned', todo: 'planned', in_progress: 'building', in_review: 'in_pr', done: 'qa_verified', cancelled: 'cancelled' } as const)[to];
    into.cards = [{ ...card, state: to, stage, state_since: new Date().toISOString() }, ...into.cards];
  }

  /** Edits the card and any open detail at once, then saves; a refusal puts the server's state back. */
  async edit(id: string, patch: WorkEdit): Promise<boolean> {
    const board = this.board;
    if (board) {
      for (const col of board.columns) {
        const i = col.cards.findIndex((k) => k.id === id);
        if (i >= 0) col.cards[i] = { ...col.cards[i], ...(patch as Partial<WorkCard>) };
      }
    }
    const view = this.details.get(id);
    if (view) this.details.set(id, { ...view, work: { ...view.work, ...(patch as Partial<WorkView['work']>) } });
    return this.act(() => api.edit(id, patch), id);
  }

  moveBy(card: WorkCard, step: -1 | 1) {
    const i = WORK_STATES.indexOf(card.state);
    const to = WORK_STATES[i + step];
    if (i >= 0 && to) void this.move(card.id, to);
  }

  /** Runs `fn`, toasts its error and refreshes the board and any open detail; true on success. */
  async act(fn: () => Promise<unknown>, workId?: string | null): Promise<boolean> {
    try {
      await fn();
      return true;
    } catch (e) {
      this.toast((e as Error).message);
      return false;
    } finally {
      void this.refresh();
      if (workId && (this.expanded.has(workId) || this.drawerId === workId || this.watching.has(workId) || this.details.has(workId)))
        void this.loadDetail(workId);
    }
  }

  /** Takes the decision off Needs you at once and puts it back if the server refuses. */
  async resolveDecision(id: string, fn: () => Promise<unknown>, workId?: string | null): Promise<boolean> {
    const board = this.board;
    const before = board?.needs_you;
    if (board) board.needs_you = board.needs_you.filter((d) => d.id !== id);
    const home = this.home;
    const homeBefore = home?.needs_me.decisions;
    if (home) home.needs_me.decisions = home.needs_me.decisions.filter((d) => d.id !== id);
    const ok = await this.act(fn, workId);
    if (!ok && board && before) board.needs_you = before;
    if (!ok && home && homeBefore) home.needs_me.decisions = homeBefore;
    void this.loadHome();
    return ok;
  }

  toast(text: string, tone: 'error' | 'info' = 'error') {
    const id = ++this.#toastSeq;
    this.toasts = [...this.toasts, { id, text, tone }];
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), 6000);
  }
}

export const live = new Live();
