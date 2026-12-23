import type { Message, MessageKind, RoomRef, StreamPost } from '../../lib/types';

/** Messages from one sender within this long of each other read as one block. */
const GROUP_MS = 5 * 60_000;

/** What the room shows (LOOM-316): the owner's overview at `/room`, Needs you at `/room/owner`, a desk thread at
 *  `/room/desk/<session|all>`, and a channel (agents' All, a repo, an item) at `/room/<id>`. */
export type View = { kind: 'overview' } | { kind: 'needs' } | { kind: 'desk'; id: string } | { kind: 'channel'; id: string };

export const channelPath = (id: string) => `/room/${encodeURIComponent(id)}`;
export const deskPath = (desk: string) => `/room/desk/${encodeURIComponent(desk)}`;

export function viewOf(path: string): View {
  const desk = /^\/room\/desk\/([^/]+)/.exec(path);
  if (desk) return { kind: 'desk', id: decodeURIComponent(desk[1]) };
  const m = /^\/room\/([^/]+)/.exec(path);
  if (!m) return { kind: 'overview' };
  const id = decodeURIComponent(m[1]);
  return id === 'owner' ? { kind: 'needs' } : { kind: 'channel', id };
}

/** The channel a view reads its stream from: an agents' channel, else none. */
export function channelOf(path: string): string {
  const v = viewOf(path);
  return v.kind === 'channel' ? v.id : v.kind === 'needs' ? 'owner' : v.kind === 'desk' ? `desk:${v.id}` : 'overview';
}

/** Two letters for a member's chip: "Kaze" KA, "Kaze/builder-2" B2, the owner "You". */
export function initials(name: string): string {
  const last = name.split('/').pop() ?? name;
  const m = /^([a-z])[a-z]*-(\w)/i.exec(last);
  if (m) return `${m[1]}${m[2]}`.toUpperCase();
  const words = last.split(/[\s._-]+/).filter(Boolean);
  return (words.length > 1 ? words[0][0] + words[1][0] : last.slice(0, 2)).toUpperCase();
}

/** A stable hue per member, so the same session always reads the same. */
export function hue(name: string): number {
  let h = 0;
  for (const c of name.split('/')[0]) h = (h * 31 + c.charCodeAt(0)) % 360;
  return h;
}

export const seqOf = (m: Pick<Message, 'id'>) => Number(m.id.slice(2)) || 0;

export const isOwner = (m: Message) => !m.from_session && !m.from_actor.includes(':');

export function sender(m: Message): string {
  if (isOwner(m)) return 'You';
  return m.from_name ?? (m.from_session ? m.from_session.slice(0, 8) : m.from_actor);
}

/** A message's kind as a plain word on its header; a note needs none. */
export const KIND_WORD: Record<MessageKind, string> = {
  fyi: '',
  request: 'question',
  reply: 'reply',
  handoff: 'handoff',
  ack: 'accepted',
};

/** For each post, the ids the posts above it in the channel already showed (and the item channel's own id), so a
 *  post's link row leaves them out. */
export function shownBefore(posts: Message[], refs: Record<string, RoomRef>, own?: string): Set<string>[] {
  const seen = new Set<string>(own ? [own] : []);
  return posts.map((p) => {
    const before = new Set(seen);
    for (const r of refsIn(p.text, refs)) seen.add(r.id);
    return before;
  });
}

/** Whether `p` continues the block `prev` started: same sender, same day, close in time, and neither is a request. */
export function continues(prev: StreamPost | undefined, p: StreamPost): boolean {
  if (!prev || sender(prev) !== sender(p) || p.kind !== 'fyi' || prev.kind !== 'fyi' || !sameDay(prev, p)) return false;
  return Date.parse(p.at) - Date.parse(prev.at) <= GROUP_MS;
}

const dayKey = (at: string) => new Date(at).toDateString();

/** Whether two messages were sent on the same local day; a stream draws a day line between two that weren't. */
export const sameDay = (a: Pick<Message, 'at'> | undefined, b: Pick<Message, 'at'>) => !!a && dayKey(a.at) === dayKey(b.at);

/** "Today", "Yesterday", else the weekday and date, as a chat's day line reads. */
export function dayLabel(at: string, now: number): string {
  const day = new Date(at);
  const today = new Date(now);
  if (day.toDateString() === today.toDateString()) return 'Today';
  if (day.toDateString() === new Date(now - 86_400_000).toDateString()) return 'Yesterday';
  const year = day.getFullYear() === today.getFullYear() ? undefined : 'numeric';
  return day.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long', year });
}

/** The clock time a message header shows ("1:49 PM"); its full date is the tooltip. */
export const clockTime = (at: string) => new Date(at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' });

export type Piece = { text: string } | { ref: string };

const REF = /(https:\/\/github\.com\/[^\s/]+\/[^\s/]+\/pull\/\d+|\b[A-Z][A-Z0-9]{0,9}-\d+\b)/g;

/** A message's text with the ids it mentions split out, so they render as links. */
export function pieces(text: string, refs: Record<string, RoomRef>): Piece[] {
  const out: Piece[] = [];
  let at = 0;
  for (const m of text.matchAll(REF)) {
    if (!refs[m[0]]) continue;
    if (m.index > at) out.push({ text: text.slice(at, m.index) });
    out.push({ ref: m[0] });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ text: text.slice(at) });
  return out;
}

/** Turns the ids a rendered message mentions into links in place: text outside links and code only. A link inside
 *  the board carries `data-internal`, for the caller's in-app navigation. */
export function linkRefs(root: HTMLElement, refs: Record<string, RoomRef>, to: (r: RoomRef) => { href: string; label: string; external: boolean }) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) => (n.parentElement?.closest('a, code, pre') ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  const nodes: Text[] = [];
  while (walker.nextNode()) nodes.push(walker.currentNode as Text);
  for (const node of nodes) {
    const parts = pieces(node.data, refs);
    if (!parts.some((p) => 'ref' in p)) continue;
    const frag = document.createDocumentFragment();
    for (const p of parts) {
      if ('text' in p) {
        frag.append(p.text);
        continue;
      }
      const r = to(refs[p.ref]);
      const a = document.createElement('a');
      a.className = 'ref';
      a.href = r.href;
      a.textContent = r.label;
      if (r.external) {
        a.target = '_blank';
        a.rel = 'noopener';
      } else a.dataset.internal = '';
      frag.append(a);
    }
    node.replaceWith(frag);
  }
}

export function refsIn(text: string, refs: Record<string, RoomRef>): RoomRef[] {
  const seen = new Set<string>();
  for (const m of text.matchAll(REF)) if (refs[m[0]]) seen.add(m[0]);
  return [...seen].map((id) => refs[id]);
}

export interface Draft {
  kind: 'fyi' | 'request' | 'handoff' | 'pin' | 'decide';
  to?: string;
  text: string;
  by?: string;
  decision?: string;
}

export const COMMANDS = [
  { name: '/ask', hint: '@who question [--by 30m]', about: 'a request that waits for a reply' },
  { name: '/handoff', hint: '@who what is handed over', about: "hand this item's work to a member" },
  { name: '/pin', hint: 'a fact everyone should see', about: 'pin it on this channel' },
  { name: '/decide', hint: 'D-n your answer', about: 'answer an open decision' },
];

/** What the composer's text asks for: the same verbs as the CLI, with `@who` as the recipient. */
export function parse(raw: string): Draft | { error: string } {
  let text = raw.trim();
  let kind: Draft['kind'] = 'fyi';
  const cmd = /^\/(ask|handoff|pin|decide)\b\s*/.exec(text);
  if (cmd) {
    kind = cmd[1] === 'ask' ? 'request' : (cmd[1] as Draft['kind']);
    text = text.slice(cmd[0].length);
  } else if (text.startsWith('/')) {
    return { error: `Unknown command ${text.split(/\s/)[0]}: try /ask, /handoff, /pin or /decide.` };
  }
  if (kind === 'decide') {
    const d = /^(D-\d+)\s+([\s\S]+)$/.exec(text);
    return d ? { kind, decision: d[1], text: d[2].trim() } : { error: 'Write /decide D-n and your answer.' };
  }
  let by: string | undefined;
  const due = /\s--by\s+(\d+[smhd])\s*$/.exec(text);
  if (kind === 'request' && due) {
    by = due[1];
    text = text.slice(0, due.index).trim();
  }
  let to: string | undefined;
  const at = /^@([^\s]+)\s*/.exec(text);
  if (at && kind !== 'pin') {
    to = at[1];
    text = text.slice(at[0].length);
  }
  if (!text) return { error: 'Nothing to send.' };
  if (kind === 'handoff' && !to) return { error: 'Write /handoff @who and what you hand over.' };
  return { kind, to, text, by };
}

/** The `@` or `#` word the caret is in, for completion. */
export function wordAt(text: string, caret: number): { start: number; sigil: '@' | '#'; query: string } | null {
  const m = /(^|\s)([@#])([^\s@#]*)$/.exec(text.slice(0, caret));
  if (!m) return null;
  return { start: caret - m[3].length - 1, sigil: m[2] as '@' | '#', query: m[3].toLowerCase() };
}

/** "2h", "4m": how long something has waited. */
export function waited(at: string, now: number): string {
  const mins = Math.max(0, Math.round((now - Date.parse(at)) / 60_000));
  if (mins < 60) return `${mins}m`;
  if (mins < 48 * 60) return `${Math.round(mins / 60)}h`;
  return `${Math.round(mins / 1440)}d`;
}

/** A place ⌘K jumps to. */
export interface Place {
  href: string;
  label: string;
  hint: string;
  group: string;
  badge?: number;
}
