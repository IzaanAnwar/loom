// The side card for what the owner picked: a resident (its work now, its helpers, talk to it, step inside), a
// district (its tower's numbers), a roadblock (who it stops and what clears it) or a shared place. Every number is
// a field loom sent.
import { h } from '../dom';
import { ago, residentMinutes } from './clock';
import { yardLine } from './yard';
import type { Target } from './labels';
import type { TownModel } from './model';
import type { Clear, ResidentView } from './types';

export interface CardActions {
  pick(t: Target): void;
  talk(r: ResidentView): void;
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

export function cardFor(model: TownModel, t: Target, a: CardActions): HTMLElement | null {
  const close = h('button', { type: 'button', class: 'btn ghost close', 'aria-label': 'Close', onclick: () => a.close() }, 'Esc');
  const body = (...kids: (Node | string | null | false)[]) => h('section', { class: 'card', 'aria-label': 'Details' }, close, ...kids);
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
      h('div', { class: 'row-acts' },
        btn(`Talk to ${r.name}`, () => a.talk(r), 'primary'),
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
    return body(
      head(name, hue, [line]),
      t.id === 'yard' && model.hall ? h('p', { class: 'p' }, yardLine(model.hall.yard)) : '',
      ...waiting.map((r) => h('button', { type: 'button', class: 'law', onclick: () => a.pick({ kind: 'resident', id: r.id }) }, h('i', { style: `background:${model.districts.get(r.district)?.hue ?? '#9AA0AA'}` }), h('div', {}, h('b', {}, r.name), h('div', { class: 'd' }, r.action ?? r.status)), h('span', { class: 'needpill' }, String(r.needs_you)))),
      ...plaques.map((p) => h('div', { class: 'law' }, h('i', { style: 'background:#8C8478' }), h('div', {}, h('b', {}, p.name), ' ', h('span', { class: 'tert' }, `${p.role}${p.of ? ` of ${p.of}` : ''}`), h('div', { class: 'd' }, `${p.from} – ${p.to} · ${p.built}`)))),
    );
  }
  return null;
}

function blockLine(model: TownModel, id: string, a: CardActions) {
  const b = model.blocks.get(id);
  if (!b) return '';
  return h('button', { type: 'button', class: 'blocked-row', onclick: () => a.pick({ kind: 'block', id }) }, h('b', {}, 'Blocked: '), b.title);
}
