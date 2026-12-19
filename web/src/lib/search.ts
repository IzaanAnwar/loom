import { navigate } from './router.svelte';
import { ui } from './ui.svelte';
import type { IconName } from './icons/Icon.svelte';
import type { SearchKind, SearchResults, SearchRow } from './types';

const RECENT_KEY = 'loom.search.recent';
const RECENT_MAX = 3;

export interface Opened {
  id: string;
  kind: SearchKind;
  title: string;
  target: string;
}

/** The last few things opened from search, newest first; this browser only. */
export function recentOpened(): Opened[] {
  try {
    return (JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]') as Opened[]).slice(0, RECENT_MAX);
  } catch {
    return [];
  }
}

function remember(r: Opened) {
  try {
    const rest = recentOpened().filter((x) => x.id !== r.id);
    localStorage.setItem(RECENT_KEY, JSON.stringify([{ id: r.id, kind: r.kind, title: r.title, target: r.target }, ...rest].slice(0, RECENT_MAX)));
  } catch {
    // storage off: Recent stays empty
  }
}

export const PREVIEWED: SearchKind[] = ['prompt', 'answer', 'report', 'doc'];

/** Opens a row where it matched: an item in the side panel at its field, a message in the room, a moment or a
 * section in the drawer. */
export function openRow(r: Opened, terms: string[] = []) {
  remember(r);
  // LOOM-655: the owner's message or an agent's reply opens its conversation at that moment, not a preview.
  const chatAt = new URLSearchParams(r.target.split('?')[1] ?? '').get('at');
  if (PREVIEWED.includes(r.kind) && !chatAt) {
    ui.preview = { id: r.id, terms };
    return;
  }
  if (/^https?:\/\//.test(r.target)) {
    window.open(r.target, '_blank', 'noopener');
    return;
  }
  const [pathQuery, anchor] = r.target.split('#');
  const [path, query] = pathQuery.split('?');
  const msg = new URLSearchParams(query ?? '').get('m');
  const mistake = new URLSearchParams(query ?? '').get('id');
  const selector =
    anchor === 'handoff'
      ? '[data-handoff]'
      : anchor === 'pr'
        ? '[data-lineage]'
        : anchor?.startsWith('c-')
          ? `[data-comment="${CSS.escape(anchor.slice(2))}"]`
          : anchor?.startsWith('e-')
            ? `[data-entry="${CSS.escape(anchor.slice(2))}"]`
            : msg
              ? `[data-msg="${CSS.escape(msg)}"]`
              : mistake
                ? `[data-mistake="${CSS.escape(mistake)}"]`
                : null;
  const item = path.match(/^\/work\/([^/]+)$/);
  if (item) ui.openPeek(decodeURIComponent(item[1]));
  else navigate(chatAt ? `${path}?at=${encodeURIComponent(chatAt)}` : path);
  if (selector) {
    // The page renders after the route changes; scroll once the matched field is there.
    let tries = 0;
    const find = () => {
      const el = document.querySelector<HTMLElement>(selector);
      if (el) {
        el.scrollIntoView({ block: 'center' });
        el.classList.add('search-hit');
        setTimeout(() => el.classList.remove('search-hit'), 1600);
      } else if (tries++ < 30) setTimeout(find, 60);
    };
    setTimeout(find, 0);
  }
}

/** The item a session moment led to, for its "→ ITEM-n" chip and ⌥⏎. */
export function ledTo(r: SearchRow): string | null {
  if (r.kind !== 'prompt' && r.kind !== 'answer' && r.kind !== 'report') return null;
  return r.refs.find((x) => /^[A-Z][A-Z0-9]*-\d+$/.test(x) && !/^(D|M|MK|REL)-/.test(x)) ?? null;
}

/** The snippet cut into plain and matched runs. */
export function runs(snippet: string, marks: [number, number][]): { text: string; hit: boolean }[] {
  const chars = Array.from(snippet);
  const out: { text: string; hit: boolean }[] = [];
  let at = 0;
  for (const [from, len] of [...marks].sort((a, b) => a[0] - b[0])) {
    if (from < at) continue;
    if (from > at) out.push({ text: chars.slice(at, from).join(''), hit: false });
    out.push({ text: chars.slice(from, from + len).join(''), hit: true });
    at = from + len;
  }
  if (at < chars.length) out.push({ text: chars.slice(at).join(''), hit: false });
  return out;
}

export const KIND_ICON: Record<SearchKind, IconName> = {
  item: 'board',
  handoff: 'board',
  comment: 'comment',
  evidence: 'check',
  decision: 'inbox',
  mistake: 'flag',
  pr: 'pr',
  commit: 'commit',
  message: 'comment',
  session: 'agent',
  prompt: 'me',
  answer: 'agent',
  report: 'agent',
  doc: 'list',
};

/** Words the preview marks: the query's own terms (prefix from 3 characters, like the index). */
export function marker(terms: string[]): (word: string) => boolean {
  const t = terms.map((x) => x.toLowerCase());
  return (w) => {
    const lw = w.toLowerCase();
    return t.some((x) => (Array.from(x).length >= 3 ? lw.startsWith(x) : lw === x));
  };
}

/** The footer line about the meaning leg: nothing when it is on and caught up. */
export function semanticLine(index: SearchResults['index']): string {
  switch (index.semantic) {
    case 'on': {
      const pct = index.chunks ? Math.floor((100 * (index.chunks - index.waiting)) / index.chunks) : 100;
      return pct < 95 ? `Meaning search ${pct}% indexed` : '';
    }
    case 'loading':
      return 'Meaning search loading';
    case 'no_model':
      return 'Exact words only · run loom search setup for meaning';
    case 'failed':
      return 'Exact words only · the model failed to load';
    default:
      return 'Exact words only';
  }
}
