import type { Message, MessageKind, RoomRef, StreamPost } from '../../lib/types';

/** Messages from one sender within this long of each other read as one block. */
const GROUP_MS = 5 * 60_000;

/** What the room shows (CER-316): the owner's overview at `/room`, Needs you at `/room/owner`, a desk thread at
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

/** A message's text as blocks: fenced code (```), and paragraphs with `inline code` split out. */
export type Block = { code: string } | { para: string };
export function blocks(text: string): Block[] {
  const out: Block[] = [];
  const parts = text.split(/```[a-z0-9_-]*\n?/i);
  parts.forEach((p, i) => {
    if (i % 2 === 1) out.push({ code: p.replace(/\n$/, '') });
    else if (p.trim()) out.push({ para: p.replace(/^\n+|\n+$/g, '') });
  });
  return out;
}

export type Inline = { text: string } | { code: string };
export function inline(text: string): Inline[] {
  return text.split(/(`[^`\n]+`)/).filter(Boolean).map((t) => (t.startsWith('`') && t.endsWith('`') && t.length > 2 ? { code: t.slice(1, -1) } : { text: t }));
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

/** Whether `p` continues the block `prev` started: same sender, close in time, and neither is a request. */
export function continues(prev: StreamPost | undefined, p: StreamPost): boolean {
  if (!prev || sender(prev) !== sender(p) || p.kind !== 'fyi' || prev.kind !== 'fyi') return false;
  return Date.parse(p.at) - Date.parse(prev.at) < GROUP_MS;
}

export type Piece = { text: string } | { ref: string };

const REF = /(https:\/\/github\.com\/[^\s/]+\/[^\s/]+\/pull\/\d+|\b[A-Z]{1,4}-\d+\b)/g;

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
