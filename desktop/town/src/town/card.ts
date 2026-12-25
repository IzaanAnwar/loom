// The side card for what the owner picked: a resident (its work now, its helpers, talk to it, step inside), a
// district (its tower's numbers), a roadblock (who it stops and what clears it) or a shared place. Every number is
// a field loom sent.
import { h } from '../dom';
import { ago, residentMinutes } from './clock';
import { yardLine } from './yard';
import type { Target } from './labels';
import type { TownModel } from './model';
import type { HallLaw } from './transport';
import type { BlockView, Clear, LetterView, PlaqueDetail, PlotView, ResidentView, RoutePlan } from './types';

/** What the card fetched or the owner typed: kept by the page, so a redraw on a delta loses none of it. */
export interface CardState {
  /** The owner's letter to the picked resident: how it travels, the draft, and the receipts once sent. */
  talk?: { to: string; draft: string; plan?: RoutePlan; sent?: string; receipts?: LetterView[]; busy?: boolean };
  plaque?: PlaqueDetail;
  laws?: HallLaw[];
  yard?: PlotView[];
  /** The last call's failure, in loom's words. */
  error?: string;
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
  close(): void;
  /** The device's time now, epoch ms: ages and resident-minutes are worked out from it. */
  now(): number;
}

const ROLE: Record<string, string> = { builder: 'builder', reviewer: 'reviewer', research: 'researcher', designer: 'designer', qa: 'QA' };
const STATUS: Record<string, string> = { busy: 'Busy', idle: 'Idle', resting: 'Resting', waiting: 'Waiting', limited: 'At its limit', dark: 'Dark', parked: 'Parked' };
const vendor = (rt?: string) => (rt === 'codex' ? 'Codex' : rt === 'claude' ? 'Claude' : rt ?? '');
const initials = (n: string) => n.slice(0, 2);

function head(name: string, hue: string, sub: (Node | string)[], badge?: string) {
  return h('div', { class: 'ph' }, h('div', { class: 'av', style: `background:${hue}`, 'aria-hidden': 'true' }, initials(name)), h('div', {}, h('h2', {}, name, badge ? h('span', { class: 'badge' }, badge) : ''), h('div', { class: 'sub' }, ...sub)));
}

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
    if (r.since) where.push(` · ${STATUS[r.status] ?? r.status} since ${r.since}`);
    return body(
      head(r.name, hue, where, vendor(r.runtime)),
      h('div', { class: 'now' }, h('i', { class: `live ${r.status}` }), h('div', {}, h('b', {}, 'Now: '), r.action ?? STATUS[r.status] ?? r.status, r.action && r.action_at ? h('span', { class: 'tert' }, ` · ${ago(r.action_at, a.now())}`) : '', r.work ? h('div', { class: 'tert' }, `on ${r.work}`) : '')),
      r.needs_you ? h('div', { class: 'need-row' }, h('span', { class: 'needpill' }, String(r.needs_you)), ` ${r.needs_you === 1 ? 'question waits' : 'questions wait'} on you`) : '',
      r.block ? blockLine(model, r.block, a) : '',
      helpers.length ? h('div', { class: 'eyebrow' }, 'Helpers ', h('span', {}, `${helpers.length} at its stalls`)) : '',
      helpers.length ? h('div', { class: 'helpers' }, ...helpers.map((x) => h('button', { type: 'button', class: `hp ${x.status}`, 'aria-label': `${x.name}, ${ROLE[x.role ?? ''] ?? x.role}, ${x.status}`, onclick: () => a.pick({ kind: 'resident', id: x.id }) }, h('div', { class: 'av', style: `background:${hue}` }, initials(x.name)), h('b', {}, x.name), h('span', {}, ROLE[x.role ?? ''] ?? x.role ?? '')))) : '',
      st.talk?.to === r.id ? letterBox(model, r, st.talk, a) : '',
      h('div', { class: 'row-acts' },
        st.talk?.to === r.id ? null : btn(`Talk to ${r.name}`, () => a.talk(r), 'primary'),
        btn('Open conversation', () => a.conversation(r)),
        btn('Inside', () => a.inside(r)),
        r.lot?.pinned ? btn('Let loom place it', () => a.unpin(r), 'ghost') : null),
    );
  }
  if (t.kind === 'district') {
    const d = model.districts.get(t.id);
    if (!d) return null;
    const homes = model.homesIn(d.id);
    return body(
      head(d.name, d.hue, ['One floor per item in prod this month; a crane while items are in review.']),
      h('div', { class: 'chips' }, h('span', { class: 'chip land' }, h('b', {}, String(d.shipped)), ' floors'), h('span', { class: 'chip' }, `${d.review} on the crane`), d.landed ? h('span', { class: 'chip land' }, `+${d.landed} overnight`) : ''),
      h('div', { class: 'eyebrow' }, 'Homes ', h('span', {}, `${homes.length} of ${d.lots} lots`)),
      ...homes.map((r) => h('button', { type: 'button', class: 'law', onclick: () => a.pick({ kind: 'resident', id: r.id }) }, h('i', { style: `background:${d.hue}` }), h('div', {}, h('b', {}, r.name), h('div', { class: 'd' }, r.action ?? r.status)), r.needs_you ? h('span', { class: 'needpill' }, String(r.needs_you)) : '')),
    );
  }
  if (t.kind === 'block') {
    const b = model.blocks.get(t.id);
    if (!b) return null;
    const stops = b.stops.map((id) => model.residents.get(id)).filter((r): r is ResidentView => !!r);
    return body(
      head(b.kind === 'ci' ? 'CI' : b.kind, b.severity === 'stops' ? '#C2332B' : '#B8860B', [b.title]),
      h('p', { class: 'p' }, `Since ${b.since}. It ${b.severity === 'stops' ? 'stops' : 'slows'} ${b.blast.residents} ${b.blast.residents === 1 ? 'resident' : 'residents'}, ${residentMinutes(b.blast, a.now())} resident-minutes so far.`),
      stops.length ? h('div', { class: 'eyebrow' }, 'Waiting') : '',
      ...stops.map((r) => h('button', { type: 'button', class: 'law', onclick: () => a.pick({ kind: 'resident', id: r.id }) }, h('i', { style: 'background:#9AA0AA' }), h('div', {}, h('b', {}, r.name), h('div', { class: 'd' }, r.action ?? r.status)))),
      b.clears.length ? h('div', { class: 'eyebrow' }, 'What clears it') : '',
      ...b.clears.map((c) => h('div', { class: 'clear' }, btn(c.label, () => a.clear(c), c.act === 'prod' ? 'danger' : 'primary'), c.effect ? h('span', { class: 'tert' }, c.effect) : '')),
    );
  }
  if (t.kind === 'place') {
    const s = model.summary;
    const words: Record<string, [string, string, string]> = {
      door: ['Your door', '#F08A2E', `${s.need_you} need you. Who waits on you, oldest first.`],
      hall: ['Town hall', '#7C8DA6', `${s.laws} laws: the standing grants agents read before they ask you.`],
      everyone: ['Everyone', '#0F1A24', s.everyone ? `${s.everyone.from} · ${s.everyone.at}: ${s.everyone.text}` : 'No message to everyone yet.'],
      yard: ['Workshop yard', '#E8D2A4', `${s.yard} experiments in sandbox branches.`],
      memory: ['Memory lane', '#8C8478', `${s.plaques} plaques: everyone who retired.`],
      disk: ['Disk', '#5FB7D0', s.disk_free_gb === undefined ? '' : `${s.disk_free_gb} GB free.`],
    };
    const [name, hue, line] = words[t.id] ?? [t.id, '#9AA0AA', ''];
    const waiting = t.id === 'door' ? [...model.residents.values()].filter((r) => r.needs_you).sort((x, y) => (y.needs_you ?? 0) - (x.needs_you ?? 0)) : [];
    const plaques = t.id === 'memory' ? [...model.plaques.values()] : [];
    // the asks at the door, oldest first, each with what answers it
    const asks = t.id === 'door' ? [...model.blocks.values()].filter((b) => b.kind === 'ask' || b.kind === 'gate').sort((x, y) => x.blast.since - y.blast.since) : [];
    if (t.id === 'memory' && st.plaque) return body(...plaqueCard(st.plaque, a));
    return body(
      head(name, hue, [line]),
      t.id === 'yard' && model.hall ? h('p', { class: 'p' }, yardLine(model.hall.yard)) : '',
      t.id === 'yard' ? plots(st.yard) : '',
      t.id === 'hall' ? laws(st.laws, a) : '',
      asks.length ? h('div', { class: 'eyebrow' }, 'Asks ', h('span', {}, String(asks.length))) : '',
      ...asks.map((b) => askRow(b, a)),
      waiting.length ? h('div', { class: 'eyebrow' }, 'Waiting on you') : '',
      ...waiting.map((r) => h('button', { type: 'button', class: 'law', onclick: () => a.pick({ kind: 'resident', id: r.id }) }, h('i', { style: `background:${model.districts.get(r.district)?.hue ?? '#9AA0AA'}` }), h('div', {}, h('b', {}, r.name), h('div', { class: 'd' }, r.action ?? r.status)), h('span', { class: 'needpill' }, String(r.needs_you)))),
      ...plaques.map((p) => h('button', { type: 'button', class: 'law', onclick: () => a.plaque(p.id) }, h('i', { style: 'background:#8C8478' }), h('div', {}, h('b', {}, p.name), ' ', h('span', { class: 'tert' }, `${p.role ?? ''}${p.of ? ` of ${p.of}` : ''}`), h('div', { class: 'd' }, `${p.from} – ${p.to} · ${p.built}`)))),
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
    ...receipts.map((l) => receiptRow(model, l)),
    ...mine.filter((l) => !receipts.some((x) => x.id === l.id && x.to === l.to)).map((l) => receiptRow(model, l)),
  );
}

function receiptRow(model: TownModel, l: LetterView) {
  const to = model.residents.get(l.to)?.name ?? l.to;
  return h('div', { class: 'law receipt' }, h('i', { class: `mail ${l.state}` }), h('div', {}, h('b', {}, `${LETTER[l.state] ?? l.state}`), ` · ${to}`, h('div', { class: 'd' }, `${l.text}${l.via ? ` · ${l.via}` : ''} · ${l.at}`)));
}

/** A retired resident's record: what it built, its runs, its merged PRs and finished items. */
function plaqueCard(p: PlaqueDetail, a: CardActions): (Node | string)[] {
  const back = h('button', { type: 'button', class: 'link', onclick: () => a.pick({ kind: 'place', id: 'memory' }) }, 'Memory lane');
  return [
    head(p.name, '#8C8478', [`${p.role ?? 'resident'}${p.of ? ` of ${p.of}` : ''} · ${p.from} – ${p.to}`]),
    h('p', { class: 'p' }, p.built),
    h('div', { class: 'chips' }, h('span', { class: 'chip land' }, h('b', {}, String(p.prs)), ' PRs merged'), h('span', { class: 'chip' }, `${p.items} items done`)),
    p.merged.length ? h('div', { class: 'eyebrow' }, 'Merged') : '',
    ...p.merged.map((m) => h('div', { class: 'law' }, h('i', { style: 'background:#23845A' }), h('div', {}, h('b', {}, m.title), h('div', { class: 'd' }, `${m.url} · ${m.at}`)))),
    p.done.length ? h('div', { class: 'eyebrow' }, 'Done') : '',
    ...p.done.map((d) => h('div', { class: 'law' }, h('i', { style: 'background:#7C8DA6' }), h('div', {}, h('b', {}, d.id), ` ${d.title}`, h('div', { class: 'd' }, d.at)))),
    p.runs.length ? h('div', { class: 'eyebrow' }, 'Runs ', h('span', {}, String(p.runs.length))) : '',
    ...p.runs.map((r) => h('div', { class: 'law' }, h('i', { style: 'background:#9AA0AA' }), h('div', {}, h('b', {}, r.work ?? r.id), h('div', { class: 'd' }, `${r.started}${r.ended ? ` – ${r.ended}` : ''}${r.outcome ? ` · ${r.outcome}` : ''}`)))),
    h('div', { class: 'row-acts' }, back),
  ];
}

/** The town hall's laws: each with its uses and latest receipts; a standing one can be revoked, a revoked one made again. */
function laws(list: HallLaw[] | undefined, a: CardActions) {
  if (!list) return h('p', { class: 'p tert' }, 'Reading the laws…');
  if (!list.length) return h('p', { class: 'p tert' }, 'No laws yet. When an ask could stand for its kind, its roadblock offers “Make it a law”.');
  return h('div', {},
    ...list.map((l) => h('div', { class: 'law' },
      h('i', { style: `background:${l.revoked_at ? '#9AA0AA' : '#7C8DA6'}` }),
      h('div', {},
        h('b', {}, l.id), ` ${l.label}`,
        h('div', { class: 'd' }, l.revoked_at ? `Revoked ${l.revoked_at}` : `Made ${l.made_at} · used ${l.uses} ${l.uses === 1 ? 'time' : 'times'}${l.last_used ? `, last ${l.last_used}` : ''}`),
        ...l.receipts.slice(-3).map((r) => h('div', { class: 'd' }, `${r.at}: ${r.what}`))),
      l.revoked_at ? btn('Make again', () => a.remake(l.kind), 'ghost') : btn('Revoke', () => a.revoke(l.id), 'danger'))));
}

/** The yard's plots: each experiment's branch, who opened it and until when. */
function plots(list: PlotView[] | undefined) {
  if (!list) return h('p', { class: 'p tert' }, 'Reading the yard…');
  if (!list.length) return h('p', { class: 'p tert' }, 'No experiments in the yard.');
  return h('div', {}, ...list.map((p) => h('div', { class: 'law' }, h('i', { style: `background:${p.state === 'open' ? '#E8D2A4' : '#9AA0AA'}` }), h('div', {}, h('b', {}, p.branch), ` · ${p.by}`, h('div', { class: 'd' }, `${p.repo} · ${p.state}${p.work ? ` → ${p.work}` : ''} · until ${p.expires_at}`)))));
}

/** An ask at the door: loom's words for it and each way to answer it. */
function askRow(b: BlockView, a: CardActions) {
  const clears = b.clears.map((c) => h('div', { class: 'clear' }, btn(c.label, () => a.clear(c), c.act === 'prod' ? 'danger' : 'primary')));
  return h('div', { class: 'law' }, h('i', { style: 'background:#F08A2E' }), h('div', {}, h('b', {}, b.title), ...clears));
}
