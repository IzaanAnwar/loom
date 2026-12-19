import type { Card, CardAssign, CardCreate, CardEdit, CardLinkPost, CardSplit, CardStory, Column, HubBoard, Overview, PersonView } from '../../lib/hub-types';
import { STAGE_LABEL } from '../../lib/stages';
import { pathOf, type Page, type Route, type Target } from './route';

/** The team hub's client: its API under /hub/api (same origin, signed-in cookie) and the data the pages share. */

export interface Me {
  id: string;
  name: string | null;
}
export interface Token {
  id: string;
  name: string;
  created_at: string;
  last_used_at: string | null;
  revoked_at: string | null;
}
/** A secret or file sent between laptops: labels only, never a value. */
export interface AuditRow {
  send_id: string;
  kind: string;
  label: string;
  from_person: string;
  to_person: string;
  size: number;
  sent_at: string;
  taken_at: string | null;
  expired_at: string | null;
  withdrawn_at?: string | null;
}

export class HubError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}

async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
  const r = await fetch(path, {
    method,
    credentials: 'same-origin',
    headers: body === undefined ? undefined : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!r.ok) {
    const msg = ((await r.json().catch(() => ({}))) as { error?: { message?: string } }).error?.message;
    throw new HubError(msg ?? r.statusText, r.status);
  }
  return (await r.json()) as T;
}

export const hubApi = {
  me: () => call<Me>('GET', '/hub/api/me'),
  cards: () => call<HubBoard>('GET', '/hub/api/cards'),
  overview: () => call<Overview>('GET', '/hub/api/overview'),
  people: () => call<PersonView[]>('GET', '/hub/api/people'),
  tokens: () => call<Token[]>('GET', '/hub/api/tokens'),
  sealed: () => call<AuditRow[]>('GET', '/hub/api/sealed'),
  report: () => call<{ day: string; text: string }>('GET', '/hub/api/report'),
  create: (c: CardCreate) => call<Card>('POST', '/hub/api/outcomes', c),
  split: (id: string, s: CardSplit) => call<Card[]>('POST', `/hub/api/outcomes/${encodeURIComponent(id)}/split`, s),
  assign: (id: string, a: CardAssign) => call<Card>('POST', `/hub/api/outcomes/${encodeURIComponent(id)}/assign`, a),
  edit: (id: string, e: CardEdit) => call<Card>('PATCH', `/hub/api/outcomes/${encodeURIComponent(id)}`, e),
  story: (id: string) => call<CardStory>('GET', `/hub/api/outcomes/${encodeURIComponent(id)}/story`),
  comment: (id: string, body: string) => call<CardStory>('POST', `/hub/api/outcomes/${encodeURIComponent(id)}/comments`, { body }),
  editComment: (id: string, cid: string, body: string) =>
    call<CardStory>('PATCH', `/hub/api/outcomes/${encodeURIComponent(id)}/comments/${encodeURIComponent(cid)}`, { body }),
  deleteComment: (id: string, cid: string) =>
    call<CardStory>('DELETE', `/hub/api/outcomes/${encodeURIComponent(id)}/comments/${encodeURIComponent(cid)}`),
  link: (id: string, l: CardLinkPost) => call<CardStory>('POST', `/hub/api/outcomes/${encodeURIComponent(id)}/links`, l),
  unlink: (id: string, other: string) =>
    call<CardStory>('DELETE', `/hub/api/outcomes/${encodeURIComponent(id)}/links/${encodeURIComponent(other)}`),
  newToken: (name: string) => call<{ token: string }>('POST', '/hub/api/tokens', { name }),
  revokeToken: (id: string) => call<unknown>('POST', `/hub/api/tokens/${encodeURIComponent(id)}/revoke`, {}),
};

export const COLUMN_LABEL: Record<Column, string> = {
  shaping: 'Shaping',
  building: 'Building',
  waiting: 'Waiting',
  on_qa: 'On QA',
  verified: 'Verified',
  shipped: 'Shipped',
};

/** Everything the pages read, refreshed every 30 seconds and after each write. */
class Hub {
  me = $state<Me | null>(null);
  signedOut = $state(false);
  error = $state<string | null>(null);
  board = $state<HubBoard | null>(null);
  overview = $state<Overview | null>(null);
  people = $state<PersonView[] | null>(null);
  tokens = $state<Token[]>([]);
  audit = $state<AuditRow[]>([]);
  /** The inbox has been read once, so an empty `audit` means nothing was sent. */
  auditLoaded = $state(false);
  daily = $state<string | null>(null);
  /** The page under any open card. */
  page = $state<Page>('overview');
  /** What the address names: a card, or one person's laptop item (shown in the card it rolls up into). */
  target = $state<Target | null>(null);

  /** The card open in the side panel, from any page. */
  get peek(): string | null {
    const t = this.target;
    if (!t) return null;
    return t.kind === 'card' ? t.id : (this.partCard(t)?.id ?? null);
  }
  /** The laptop item the address names, highlighted in its card's panel. */
  get focus(): { person: string; id: string } | null {
    return this.target?.kind === 'item' ? this.target : null;
  }

  /** The card a laptop item rolls up into, its module before its feature. */
  partCard = (t: { person: string; id: string }): Card | undefined => {
    const has = (c: Card) => c.parts.some((p) => p.person === t.person && p.work_id === t.id);
    const cards = this.board?.cards ?? [];
    return cards.find((c) => c.parent && has(c)) ?? cards.find(has);
  };

  /** What a link names that isn't on the board, once the board (and, for an item, the people) is read. */
  get missing(): string | null {
    const t = this.target;
    if (!t || !this.board) return null;
    if (t.kind === 'card') return this.card(t.id) ? null : `${t.id} isn't on the board. It was closed or never existed.`;
    if (this.partCard(t) || !this.people) return null;
    const who = this.name(t.person);
    const other = this.people.find((p) => p.id === t.person)?.other_work.find((w) => w.work_id === t.id);
    if (other) return `${who}'s ${other.label ?? t.id}, \u201c${other.title}\u201d, isn't under a card: it's their other work (${STAGE_LABEL[other.stage]}).`;
    return `${who}'s ${t.id} isn't on the hub (finished a while ago, or never sent from their laptop).`;
  }

  #push(r: Route): void {
    const path = pathOf(r);
    if (location.pathname !== path) history.pushState({ page: this.page }, '', path);
  }
  /** Opens a card over the current page; the address names the card, so it can be shared. */
  open = (id: string): void => {
    this.target = { kind: 'card', id };
    this.#push({ page: 'board', target: this.target });
  };
  /** Opens a laptop item in the card it rolls up into. */
  openItem = (person: string, id: string): void => {
    this.target = { kind: 'item', person, id };
    this.#push({ page: 'board', target: this.target });
  };
  close = (): void => {
    this.target = null;
    this.#push({ page: this.page, target: null });
  };
  go = (page: Page): void => {
    this.page = page;
    this.target = null;
    this.#push({ page, target: null });
  };
  /** The address changed (load, back, forward): `page` is the page that was under the card, when history kept it. */
  follow = (r: Route, page?: Page): void => {
    this.page = page ?? r.page;
    this.target = r.target;
  };
  /** The absolute address of a card, for Copy link. */
  link = (id: string): string => `${location.origin}${pathOf({ page: 'board', target: { kind: 'card', id } })}`;

  /** A person's display name from the board's people, else their id. */
  name = (id: string | null | undefined): string => {
    if (!id) return 'Unassigned';
    return (
      this.board?.people.find((p) => p.id === id)?.name ??
      this.people?.find((p) => p.id === id)?.name ??
      (this.me?.id === id ? this.me.name : null) ??
      id
    );
  };
  card = (id: string | null | undefined): Card | undefined => (id ? this.board?.cards.find((c) => c.id === id) : undefined);

  /** LOOM-646: one note at the foot of the page, with Undo after a removal (a Jira key, a label, a card link). */
  toast = $state<{ id: number; text: string; undo?: () => Promise<string | null> } | null>(null);
  #toastSeq = 0;
  notify = (text: string, undo?: () => Promise<string | null>): void => {
    const id = ++this.#toastSeq;
    this.toast = { id, text, undo };
    setTimeout(() => {
      if (this.toast?.id === id) this.toast = null;
    }, 8000);
  };

  /** The open card's whole history and comments (`CardStory`), read when its panel opens. */
  story = $state<CardStory | null>(null);

  async loadStory(id: string): Promise<void> {
    try {
      const s = await hubApi.story(id);
      if (this.peek === id) this.story = s;
    } catch (e) {
      if (this.peek === id) this.error = (e as Error).message;
    }
  }

  /** One card read again, put in place on the board (and its labels in the board's filter). */
  patch(c: Card): void {
    const b = this.board;
    if (!b) return;
    const i = b.cards.findIndex((x) => x.id === c.id);
    if (i < 0) return;
    b.cards[i] = c;
    b.labels = [...new Set(b.cards.flatMap((x) => x.labels))].sort();
  }

  /** A write that answers with its card (or the card's story): that card is put in place, no board read. With
   *  `board` (a link touches two cards), the board is read again. The error's words, or null. */
  write = async (w: () => Promise<Card | CardStory>, opts: { board?: boolean } = {}): Promise<string | null> => {
    try {
      const r = await w();
      const s = 'comments' in r ? r : null;
      const c = s ? s.card : (r as Card);
      this.patch(c);
      if (s) {
        if (this.peek === c.id) this.story = s;
      } else if (this.peek === c.id) {
        await this.loadStory(c.id);
      }
      if (opts.board) await this.load();
      return null;
    } catch (e) {
      return (e as Error).message;
    }
  };

  async load(): Promise<void> {
    try {
      this.me = await hubApi.me();
      this.signedOut = false;
    } catch (e) {
      if (e instanceof HubError && e.status === 401) this.signedOut = true;
      else this.error = (e as Error).message;
      return;
    }
    const settle = <T>(p: Promise<T>, set: (v: T) => void) =>
      p.then(set, (e: Error) => {
        this.error = e.message;
      });
    this.error = null;
    // A card the board doesn't have (a stale link) has no story to read: the panel reads it once the card shows.
    const open = this.card(this.peek) ? this.peek : null;
    await Promise.all([
      settle(hubApi.cards(), (v) => (this.board = v)),
      open ? this.loadStory(open) : Promise.resolve(),
      settle(hubApi.overview(), (v) => (this.overview = v)),
      settle(hubApi.people(), (v) => (this.people = v)),
      settle(hubApi.tokens(), (v) => (this.tokens = v)),
      settle(hubApi.sealed(), (v) => {
        this.audit = v;
        this.auditLoaded = true;
      }),
      hubApi.report().then(
        (v) => (this.daily = v.text),
        () => (this.daily = null),
      ),
    ]);
  }
}

export const hub = new Hub();

/** "4m", "5h", "3d": a compact age from seconds. */
export function age(secs: number): string {
  if (secs < 3600) return `${Math.max(1, Math.round(secs / 60))}m`;
  if (secs < 172800) return `${Math.round(secs / 3600)}h`;
  return `${Math.round(secs / 86400)}d`;
}

/** Seconds from an ISO time to now. */
export const secsSince = (ts: string, now = Date.now()): number => Math.max(0, (now - Date.parse(ts)) / 1000);

/** "Dec 8" from YYYY-MM-DD or an ISO time; the year only when it isn't this year. One date format on every page. */
/* eslint-disable svelte/prefer-svelte-reactivity -- plain functions of their arguments, no reactive state */
export function day(d: string, now = Date.now()): string {
  const t = new Date(d.length === 10 ? `${d}T00:00:00Z` : d);
  const year = t.getUTCFullYear() !== new Date(now).getUTCFullYear();
  return t.toLocaleDateString('en', { month: 'short', day: 'numeric', year: year ? 'numeric' : undefined, timeZone: d.length === 10 ? 'UTC' : undefined });
}

/** "Dec 1, 14:00": a day plus the time, for moments within a few days. */
export const dayTime = (ts: string): string => `${day(ts)}, ${new Date(ts).toLocaleTimeString('en', { hour: '2-digit', minute: '2-digit', hour12: false })}`;
/* eslint-enable svelte/prefer-svelte-reactivity */

/** The first letter up: server-written reasons and outside names read as sentences. */
export const cap = (s: string): string => (s ? s[0].toUpperCase() + s.slice(1) : s);

/** Server-written text for people: a capital first letter and YYYY-MM-DD dates as "Dec 9". */
export const prose = (s: string): string => cap(s.replace(/\b\d{4}-\d{2}-\d{2}\b/g, (d) => day(d)));

/** A Jira key's page on the hub's Jira site, when the site is known. */
export const jiraUrl = (key: string, site: string | null | undefined): string | undefined =>
  site && /^[a-z0-9.-]+$/i.test(site) && /^[A-Z][A-Z0-9]*-\d+$/.test(key) ? `https://${site}/browse/${key}` : undefined;

/** "1 part", "2 parts". */
export const count = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;

export const usd = (n: number): string => (n >= 100 ? `$${Math.round(n).toLocaleString('en')}` : `$${n.toFixed(2)}`);
