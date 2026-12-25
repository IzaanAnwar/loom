// The side card for what the owner picked: a resident (its work now, its helpers, talk to it, step inside), a
// district (its tower's numbers), a roadblock (who it stops and what clears it) or a shared place. Every number is
// a field loom sent.
import { h } from '../dom';
import { ago, day, residentMinutes, when } from './clock';
import { yardLine } from './yard';
import { icon, type Target } from './labels';
import type { TownModel } from './model';
import type { HallLaw, NeedRow, NeedsYou } from './transport';
import type { Clear, LetterView, PlaqueDetail, PlotView, ResidentView, RoutePlan } from './types';

/** What the card fetched or the owner typed: kept by the page, so a redraw on a delta loses none of it. */
export interface CardState {
  /** The owner's letter to the picked resident: how it travels, the draft, and the receipts once sent. */
  talk?: { to: string; draft: string; plan?: RoutePlan; sent?: string; receipts?: LetterView[]; busy?: boolean };
  plaque?: PlaqueDetail;
  laws?: HallLaw[];
  yard?: PlotView[];
  /** Needs you's rows, read when the door opens. */
  needs?: NeedsYou;
  /** The ask being answered from the door. */
  answering?: string;
  /** The last call's failure, in loom's words. */
  error?: string;
  /** The app's dock holds the conversation: the card has no letter box of its own. */
  docked?: boolean;
}

export interface CardActions {
  pick(t: Target): void;
  /** Opens the letter box under the resident's card. */
  talk(r: ResidentView): void;
  draft(text: string): void;
  send(r: ResidentView): void;
  /** The app shows the resident's conversation in Room. */
  conversation(r: ResidentView): void;
  plaque(id: string): void;
  revoke(law: string): void;
  remake(kind: string): void;
  inside(r: ResidentView): void;
  unpin(r: ResidentView): void;
  clear(c: Clear): void;
  /** The owner answers a Needs-you row from the door with one of its options. */
  answer(id: string, answer: string): void;
  close(): void;
  /** The device's time now, epoch ms: ages and resident-minutes are worked out from it. */
  now(): number;
}

const ROLE: Record<string, string> = { builder: 'builder', reviewer: 'reviewer', research: 'researcher', designer: 'designer', qa: 'QA' };
const STATUS: Record<string, string> = { busy: 'Busy', idle: 'Idle', resting: 'Resting', waiting: 'Waiting', limited: 'At its limit', dark: 'Dark', parked: 'Parked' };
const vendor = (rt?: string) => (rt === 'codex' ? 'Codex' : rt === 'claude' ? 'Claude' : rt ?? '');
const initials = (n: string) => n.slice(0, 2);

/** The session a resident's conversation lives in: its own, or its lead's for a helper. Ids are `s_<session>`. */
export function sessionOf(r: ResidentView): string {
  const id = r.kind === 'session' ? r.id : r.parent ?? r.id;
  return id.startsWith('s_') ? id.slice(2) : id;
}

/** A resident's card as plain facts, for the app's dock to show at its head: beside the dock the town draws no card
 *  of its own, so the resident has one panel. */
export interface ResidentFacts {
  resident: string;
  /** The session whose conversation is the resident's: a helper's is its lead's. */
  session: string;
  name: string;
  /** "Session in loom" or "reviewer, helper of Kai", with how long it has been in its state. */
  about: string;
  /** loom's word for its state: busy, idle, resting, waiting, limited, dark or parked. */
  state: string;
  /** What it does now, in loom's words, with how long ago that began. */
  now: string;
  /** The item it is on, by its title. */
  work?: string;
  needs: number;
  lead?: { id: string; name: string };
  helpers: { id: string; name: string; role: string; state: string }[];
  pinned: boolean;
}

export function residentFacts(model: TownModel, id: string, now: number): ResidentFacts | null {
  const r = model.residents.get(id);
  if (!r) return null;
  const d = model.districts.get(r.district);
  const lead = r.parent ? model.residents.get(r.parent) : undefined;
  const role = ROLE[r.role ?? ''] ?? r.role ?? 'helper';
  const since = r.since ? `, ${(STATUS[r.status] ?? r.status).toLowerCase()} since ${when(r.since, new Date(now))}` : '';
  const about = r.kind === 'session' ? `Session in ${d?.name ?? r.district}${since}` : `${role[0].toUpperCase()}${role.slice(1)}, helper of ${lead?.name ?? 'a session'}${since}`;
  const doing = r.action ?? STATUS[r.status] ?? r.status;
  return {
    resident: r.id,
    session: sessionOf(r),
    name: r.name,
    about,
    state: r.status,
    now: r.action && r.action_at ? `${doing} · ${ago(r.action_at, now)}` : doing,
    ...(r.work ? { work: r.work } : {}),
    needs: r.needs_you ?? 0,
    ...(lead ? { lead: { id: lead.id, name: lead.name } } : {}),
    helpers: (r.kind === 'session' ? model.helpersOf(r.id) : []).map((x) => ({ id: x.id, name: x.name, role: ROLE[x.role ?? ''] ?? x.role ?? 'helper', state: x.status })),
    pinned: !!r.lot?.pinned,
  };
}

/** A card's head: a resident's initials on its district's colour, or a place's or roadblock's icon. */
function head(name: string, hue: string, sub: (Node | string)[], badge?: string, glyph?: string) {
  const av = h('div', { class: `av${glyph ? ' glyph' : ''}`, style: `background:${hue}`, 'aria-hidden': 'true' }, glyph ? icon(glyph) : initials(name));
  return h('div', { class: 'ph' }, av, h('div', {}, h('h2', {}, name, badge ? h('span', { class: 'badge' }, badge) : ''), h('div', { class: 'sub' }, ...sub)));
}

/** A roadblock's kind in words, for its card's title. */
const BLOCK: Record<string, string> = {
  ask: 'An ask waits on you',
  gate: 'A gate waits on you',
  disk: 'Disk is nearly full',
  slot: 'Builders are queued',
  lock: 'Waiting on a lock',
  ci: "CI won't start",
  hold: 'On hold',
  limit: 'At its usage limit',
  reach: "Can't be reached",
};

const at = (a: CardActions) => new Date(a.now());

const btn = (label: string, onclick: () => void, kind = '') => h('button', { type: 'button', class: `btn ${kind}`.trim(), onclick }, label);

export function cardFor(model: TownModel, t: Target, a: CardActions, st: CardState = {}): HTMLElement | null {
  const close = h('button', { type: 'button', class: 'btn ghost close', 'aria-label': 'Close', onclick: () => a.close() }, 'Esc');
  const error = st.error ? h('p', { class: 'p err', role: 'alert' }, st.error) : '';
  const body = (...kids: (Node | string | null | false)[]) => h('section', { class: 'card', 'aria-label': 'Details' }, close, ...kids, error);
  if (t.kind === 'resident') {
    const r = model.residents.get(t.id);
    if (!r) return null;
    const d = model.districts.get(r.district);
    const hue = d?.hue ?? '#9AA0AA';
    const lead = r.parent ? model.residents.get(r.parent) : undefined;
    const helpers = r.kind === 'session' ? model.helpersOf(r.id) : [];
    const where: (Node | string)[] = r.kind === 'session' ? ['Session · lives in ', h('b', { style: `color:${hue}` }, d?.name ?? r.district)] : [`${ROLE[r.role ?? ''] ?? r.role ?? 'helper'} · helper of `, lead ? h('button', { type: 'button', class: 'link', onclick: () => a.pick({ kind: 'resident', id: lead.id }) }, lead.name) : ''];
    if (r.since) where.push(` · ${STATUS[r.status] ?? r.status} since ${when(r.since, at(a))}`);
    return body(
      head(r.name, hue, where, vendor(r.runtime)),
      h('div', { class: 'now' }, h('i', { class: `live ${r.status}` }), h('div', {}, h('b', {}, 'Now: '), r.action ?? STATUS[r.status] ?? r.status, r.action && r.action_at ? h('span', { class: 'tert' }, ` · ${ago(r.action_at, a.now())}`) : '', r.work ? h('div', { class: 'tert' }, `on ${r.work}`) : '')),
      r.needs_you ? h('div', { class: 'need-row' }, h('span', { class: 'needpill' }, String(r.needs_you)), ` ${r.needs_you === 1 ? 'question waits' : 'questions wait'} on you`) : '',
      r.block ? blockLine(model, r.block, a) : '',
      helpers.length ? h('div', { class: 'eyebrow' }, 'Helpers ', h('span', {}, `${helpers.length} at its stalls`)) : '',
      helpers.length ? h('div', { class: 'helpers' }, ...helpers.map((x) => h('button', { type: 'button', class: `hp ${x.status}`, 'aria-label': `${x.name}, ${ROLE[x.role ?? ''] ?? x.role}, ${x.status}`, onclick: () => a.pick({ kind: 'resident', id: x.id }) }, h('div', { class: 'av', style: `background:${hue}` }, initials(x.name)), h('b', {}, x.name), h('span', {}, ROLE[x.role ?? ''] ?? x.role ?? '')))) : '',
      !st.docked && st.talk?.to === r.id ? letterBox(model, r, st.talk, a) : '',
      h('div', { class: 'row-acts' },
        st.docked || st.talk?.to === r.id ? null : btn(`Talk to ${r.name}`, () => a.talk(r), 'primary'),
        st.docked ? null : btn('Open conversation', () => a.conversation(r)),
        btn('Inside', () => a.inside(r)),
        r.lot?.pinned ? btn('Let loom place it', () => a.unpin(r), 'ghost') : null),
    );
  }
  if (t.kind === 'district') {
    const d = model.districts.get(t.id);
    if (!d) return null;
    const homes = model.homesIn(d.id);
    const items = d.items ?? [];
    const review = items.filter((i) => i.state === 'review'),
      shipped = items.filter((i) => i.state === 'shipped');
    const open = (id: string) => a.clear({ label: id, op: 'work.get', args: { id }, act: 'ordinary', proof: false, who: 'anyone' });
    const row = (i: (typeof items)[number]) =>
      h('button', { type: 'button', class: 'law', title: `Open ${i.id}`, onclick: () => open(i.id) }, h('i', { style: `background:${i.state === 'review' ? '#E5B53B' : d.hue}` }), h('div', {}, h('b', {}, i.id), ' ', h('span', { class: 'd' }, i.title), h('div', { class: 'd' }, `${i.state === 'review' ? 'in review since' : 'shipped'} ${when(i.at, at(a))}`)));
    const more = (shown: number, all: number) => (all > shown ? h('div', { class: 'tert more' }, `and ${all - shown} more`) : '');
    const last = d.last ? `Last worked ${ago(Date.parse(d.last.at) / 1000, a.now())}${d.last.by ? ` by ${d.last.by}` : ''} on ${d.last.item}.` : 'Nobody has worked here yet.';
    return body(
      head(d.name, d.hue, [homes.length ? `${homes.length} ${homes.length === 1 ? 'home' : 'homes'} · ${last}` : `Nobody home. ${last}`]),
      h('div', { class: 'chips' }, h('span', { class: 'chip land' }, h('b', {}, String(d.shipped)), d.shipped === 1 ? ' floor: shipped this month' : ' floors: shipped this month'), h('span', { class: 'chip' }, h('b', {}, String(d.review)), ' on the crane: in review'), d.landed ? h('span', { class: 'chip land' }, `+${d.landed} today`) : ''),
      homes.length ? h('div', { class: 'eyebrow' }, 'Homes') : '',
      ...homes.map((r) => h('button', { type: 'button', class: 'law', onclick: () => a.pick({ kind: 'resident', id: r.id }) }, h('i', { style: `background:${d.hue}` }), h('div', {}, h('b', {}, r.name), h('div', { class: 'd' }, r.action ?? r.status)), r.needs_you ? h('span', { class: 'needpill' }, String(r.needs_you)) : '')),
      review.length ? h('div', { class: 'eyebrow' }, 'On the crane ', h('span', {}, 'in review')) : '',
      ...review.map(row),
      more(review.length, d.review),
      shipped.length ? h('div', { class: 'eyebrow' }, 'Floors ', h('span', {}, 'shipped this month')) : '',
      ...shipped.map(row),
      more(shipped.length, d.shipped),
    );
  }
  if (t.kind === 'block') {
    const b = model.blocks.get(t.id);
    if (!b) return null;
    const stops = b.stops.map((id) => model.residents.get(id)).filter((r): r is ResidentView => !!r);
    return body(
      head(BLOCK[b.kind] ?? b.kind, b.severity === 'stops' ? '#C2332B' : '#B8860B', [b.title], undefined, 'block'),
      h('p', { class: 'p' }, `Since ${when(b.since, at(a))}. It ${b.severity === 'stops' ? 'stops' : 'slows'} ${b.blast.residents} ${b.blast.residents === 1 ? 'resident' : 'residents'}, ${residentMinutes(b.blast, a.now())} resident-minutes so far.`),
      stops.length ? h('div', { class: 'eyebrow' }, 'Waiting') : '',
      ...stops.map((r) => h('button', { type: 'button', class: 'law', onclick: () => a.pick({ kind: 'resident', id: r.id }) }, h('i', { style: 'background:#9AA0AA' }), h('div', {}, h('b', {}, r.name), h('div', { class: 'd' }, r.action ?? r.status)))),
      b.clears.length ? h('div', { class: 'eyebrow' }, 'What clears it') : '',
      ...b.clears.map((c) => h('div', { class: 'clear' }, btn(c.label, () => a.clear(c), c.act === 'prod' ? 'danger' : 'primary'), c.effect ? h('span', { class: 'tert' }, c.effect) : '')),
    );
  }
  if (t.kind === 'place') {
    const s = model.summary;
    const words: Record<string, [string, string, string]> = {
      door: ['Your door', '#F08A2E', `${s.need_you} need you: the same list as Needs you, most blocking first.`],
      hall: ['Town hall', '#7C8DA6', `${s.laws} standing ${s.laws === 1 ? 'law' : 'laws'}: the grants agents read before they ask you.`],
      everyone: ['Everyone', '#0F1A24', s.everyone ? `${s.everyone.from} · ${when(s.everyone.at, at(a))}: ${s.everyone.text}` : 'No message to everyone yet.'],
      yard: ['Workshop yard', '#E8D2A4', `${s.yard} experiments in sandbox branches.`],
      memory: ['Memory lane', '#8C8478', `${s.plaques} plaques: everyone who retired.`],
      disk: ['Disk', '#5FB7D0', s.disk_free_gb === undefined ? '' : `${s.disk_free_gb} GB free.`],
    };
    const [name, hue, line] = words[t.id] ?? [t.id, '#9AA0AA', ''];
    const plaques = t.id === 'memory' ? [...model.plaques.values()] : [];
    if (t.id === 'memory' && st.plaque) return body(...plaqueCard(st.plaque, a));
    return body(
      head(name, hue, [line], undefined, t.id),
      t.id === 'yard' && model.hall ? h('p', { class: 'p' }, yardLine(model.hall.yard)) : '',
      t.id === 'yard' ? plots(st.yard, at(a)) : '',
      t.id === 'hall' ? laws(st.laws, a) : '',
      t.id === 'door' ? door(st, a) : '',
      ...plaques.map((p) => h('button', { type: 'button', class: 'law', onclick: () => a.plaque(p.id) }, h('i', { style: 'background:#8C8478' }), h('div', {}, h('b', {}, p.name), ' ', h('span', { class: 'tert' }, `${p.role ?? ''}${p.of ? ` of ${p.of}` : ''}`), h('div', { class: 'd' }, `${day(p.from, at(a))} – ${day(p.to, at(a))} · ${p.built}`)))),
    );
  }
  return null;
}

function blockLine(model: TownModel, id: string, a: CardActions) {
  const b = model.blocks.get(id);
  if (!b) return '';
  return h('button', { type: 'button', class: 'blocked-row', onclick: () => a.pick({ kind: 'block', id }) }, h('b', {}, 'Blocked: '), b.title);
}

const LETTER: Record<string, string> = {
  queued: 'Waiting to go',
  offered: 'Offered',
  confirmed: 'Read',
  answered: 'Answered',
  held: 'Held',
  parked: 'Parked',
  proxied: 'Through its session',
  returned: 'Returned',
};

/** The letter box: how a letter reaches the resident and what it costs, the draft, then each receipt. */
function letterBox(model: TownModel, r: ResidentView, talk: NonNullable<CardState['talk']>, a: CardActions) {
  const plan = talk.plan;
  const cost = plan ? `${plan.note}${plan.turns ? ` · ${plan.turns} ${plan.turns === 1 ? 'turn' : 'turns'}` : ' · no model turn'}` : 'Reading how it travels…';
  const mine = [...model.letters.values()].filter((l) => l.to === r.id && l.from === 'owner');
  const receipts = talk.receipts ?? [];
  const field = h('textarea', { class: 'say', rows: 3, maxlength: 4000, 'aria-label': `Letter to ${r.name}`, placeholder: `Write to ${r.name}`, oninput: (e) => a.draft((e.target as HTMLTextAreaElement).value) });
  field.value = talk.draft;
  return h('div', { class: 'talk' },
    h('div', { class: 'eyebrow' }, 'Letter ', h('span', {}, cost)),
    field,
    h('div', { class: 'row-acts' }, btn(talk.busy ? 'Sending…' : 'Send', () => a.send(r), 'primary')),
    ...receipts.map((l) => receiptRow(model, l, at(a))),
    ...mine.filter((l) => !receipts.some((x) => x.id === l.id && x.to === l.to)).map((l) => receiptRow(model, l, at(a))),
  );
}

function receiptRow(model: TownModel, l: LetterView, now: Date) {
  const to = model.residents.get(l.to)?.name ?? l.to;
  return h('div', { class: 'law receipt' }, h('i', { class: `mail ${l.state}` }), h('div', {}, h('b', {}, `${LETTER[l.state] ?? l.state}`), ` · ${to}`, h('div', { class: 'd' }, `${l.text}${l.via ? ` · ${l.via}` : ''} · ${when(l.at, now)}`)));
}

/** A retired resident's record: what it built, its runs, its merged PRs and finished items. */
function plaqueCard(p: PlaqueDetail, a: CardActions): (Node | string)[] {
  const back = h('button', { type: 'button', class: 'link', onclick: () => a.pick({ kind: 'place', id: 'memory' }) }, 'Memory lane');
  const now = at(a);
  return [
    head(p.name, '#8C8478', [`${p.role ?? 'resident'}${p.of ? ` of ${p.of}` : ''} · ${day(p.from, now)} – ${day(p.to, now)}`], undefined, 'memory'),
    h('p', { class: 'p' }, p.built),
    h('div', { class: 'chips' }, h('span', { class: 'chip land' }, h('b', {}, String(p.prs)), p.prs === 1 ? ' PR merged' : ' PRs merged'), h('span', { class: 'chip' }, `${p.items} ${p.items === 1 ? 'item' : 'items'} done`)),
    p.merged.length ? h('div', { class: 'eyebrow' }, 'Merged') : '',
    ...p.merged.map((m) => h('div', { class: 'law' }, h('i', { style: 'background:#23845A' }), h('div', {}, h('b', {}, m.title), h('div', { class: 'd' }, `${m.url} · ${when(m.at, now)}`)))),
    p.done.length ? h('div', { class: 'eyebrow' }, 'Done') : '',
    ...p.done.map((d) => h('div', { class: 'law' }, h('i', { style: 'background:#7C8DA6' }), h('div', {}, h('b', {}, d.id), ` ${d.title}`, h('div', { class: 'd' }, when(d.at, now))))),
    p.runs.length ? h('div', { class: 'eyebrow' }, 'Runs ', h('span', {}, String(p.runs.length))) : '',
    ...p.runs.map((r) => h('div', { class: 'law' }, h('i', { style: 'background:#9AA0AA' }), h('div', {}, h('b', {}, r.work ?? r.id), h('div', { class: 'd' }, `${when(r.started, now)}${r.ended ? ` – ${when(r.ended, now)}` : ''}${r.outcome ? ` · ${r.outcome}` : ''}`)))),
    h('div', { class: 'row-acts' }, back),
  ];
}

/** The town hall's laws: each with its uses and latest receipts; a standing one can be revoked, a revoked one made again. */
function laws(list: HallLaw[] | undefined, a: CardActions) {
  const now = at(a);
  if (!list) return h('p', { class: 'p tert' }, 'Reading the laws…');
  if (!list.length) return h('p', { class: 'p tert' }, 'No laws yet. When an ask could stand for its kind, its roadblock offers “Make it a law”.');
  return h('div', {},
    ...list.map((l) => h('div', { class: 'law' },
      h('i', { style: `background:${l.revoked_at ? '#9AA0AA' : '#7C8DA6'}` }),
      h('div', {},
        h('b', {}, l.id), ` ${l.label}`,
        h('div', { class: 'd' }, l.revoked_at ? `Revoked ${when(l.revoked_at, now)}` : `Made ${when(l.made_at, now)} · used ${l.uses} ${l.uses === 1 ? 'time' : 'times'}${l.last_used ? `, last ${when(l.last_used, now)}` : ''}`),
        ...l.receipts.slice(-3).map((r) => h('div', { class: 'd' }, `${when(r.at, now)}: ${r.what}`))),
      l.revoked_at ? btn('Make again', () => a.remake(l.kind), 'law-act') : btn('Revoke', () => a.revoke(l.id), 'law-act'))));
}

/** The yard's plots: each experiment's branch, who opened it and until when. */
function plots(list: PlotView[] | undefined, now: Date) {
  if (!list) return h('p', { class: 'p tert' }, 'Reading the yard…');
  if (!list.length) return h('p', { class: 'p tert' }, 'No experiments in the yard.');
  return h('div', {}, ...list.map((p) => h('div', { class: 'law' }, h('i', { style: `background:${p.state === 'open' ? '#E8D2A4' : '#9AA0AA'}` }), h('div', {}, h('b', {}, p.branch), ` · ${p.by}`, h('div', { class: 'd' }, `${p.repo} · ${p.state}${p.work ? ` → ${p.work}` : ''} · until ${when(p.expires_at, now)}`)))));
}

/** Needs you's rows, nested ones included, in its order. */
function flat(rows: NeedRow[]): NeedRow[] {
  return rows.flatMap((r) => [r, ...flat(r.under ?? [])]);
}

/** Inline buttons only for a plain ask that is ready: its few options, none behind Touch ID. Anything else, a plan
 *  above all, opens on Today. loom checks the same again when the answer arrives. */
export function inlineAnswers(r: NeedRow): NeedRow['actions'] {
  const plain = !r.plan && (r.kind === 'decision' || r.kind === 'command') && r.state === 'ready' && r.actions.length > 0 && r.actions.length <= 3;
  return plain && r.actions.every((x) => x.op === 'decision.answer' && !x.touch_id) ? r.actions : [];
}

/** The door: every Needs-you row, each with a way to answer it here or open it where it lives. */
function door(st: CardState, a: CardActions) {
  if (!st.needs) return h('p', { class: 'p tert' }, 'Reading what needs you…');
  const rows = flat(st.needs.rows);
  if (!rows.length) return h('p', { class: 'p tert' }, 'Nothing needs you.');
  return h('div', {}, ...rows.map((r) => needRow(r, st.answering === r.id, a)));
}

function needRow(r: NeedRow, busy: boolean, a: CardActions) {
  const answers = inlineAnswers(r);
  const decision = r.kind === 'decision' || r.kind === 'gate' || r.kind === 'command';
  const open: Clear = decision
    ? { label: 'Open', op: 'decision.card', args: { id: r.id }, act: 'ordinary', proof: false, who: 'owner' }
    : { label: 'Open', op: 'needs_you.get', args: {}, act: 'ordinary', proof: false, who: 'owner' };
  const acts = answers.map((x, i) => {
    const b = btn(x.label, () => a.answer(r.id, String(x.args.answer)), i === 0 ? 'primary' : '');
    if (busy) b.setAttribute('disabled', '');
    return b;
  });
  return h('div', { class: `law need ${r.state}` },
    h('i', { style: `background:${r.state === 'ready' ? '#F08A2E' : '#9AA0AA'}` }),
    h('div', {},
      h('b', {}, r.what),
      r.unblocks ? h('div', { class: 'd' }, `Unblocks ${r.unblocks}`) : '',
      h('div', { class: 'row-acts' }, ...acts, btn('Open', () => a.clear(open), answers.length ? 'ghost' : 'primary'))));
}
