// Words over the town, as DOM: district names and their numbers, the shared places, a tag per resident (at most
// 40 on screen, by priority), a "!" over a home whose session waits on the owner, and a chip per roadblock.
// Every number shown is one loom sent.
import * as THREE from 'three';
import { CSS2DObject } from 'three/addons/renderers/CSS2DRenderer.js';
import { h } from '../dom';
import { ago } from './clock';
import type { Places } from './layout';
import type { TownModel } from './model';
import type { SceneSpec } from './spec';
import type { BlockView } from './types';
import { declutter, type Box, type Item } from './declutter';

export const MAX_TAGS = 40;
/** How long a speech bubble stays over a resident. */
export const BUBBLE_MS = 5_000;
/** Helper tags show only this close. */
export const HELPER_TAGS_WITHIN = 45;
/** Roadblock chips show only their icon beyond this distance. */
const FAR_LABELS_M = 120;

export type Target =
  | { kind: 'district'; id: string }
  | { kind: 'resident'; id: string }
  | { kind: 'place'; id: 'door' | 'hall' | 'everyone' | 'ideas' | 'yard' | 'memory' | 'disk' }
  | { kind: 'block'; id: string };

const ICON: Record<string, string> = {
  door: '<svg viewBox="0 0 20 20"><path d="M5 2h10v16H5z M12 10h1" fill="none" stroke="currentColor" stroke-width="1.8"/></svg>',
  hall: '<svg viewBox="0 0 20 20"><path d="M2 8l8-5 8 5M4 8v8M8 8v8M12 8v8M16 8v8M2 17h16" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>',
  everyone: '<svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="7" fill="none" stroke="currentColor" stroke-width="1.6"/><circle cx="10" cy="10" r="2.5" fill="currentColor"/></svg>',
  ideas: '<svg viewBox="0 0 20 20"><path d="M10 2a5 5 0 0 0-3 9v3h6v-3a5 5 0 0 0-3-9zM8 17h4" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>',
  yard: '<svg viewBox="0 0 20 20"><path d="M3 17V8l7-5 7 5v9H3z M8 17v-5h4v5" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>',
  memory: '<svg viewBox="0 0 20 20"><path d="M5 18V7a5 5 0 0 1 10 0v11z M8 9h4M8 12h4" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>',
  disk: '<svg viewBox="0 0 20 20"><path d="M5 3h10v14H5zM5 7h10" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>',
  cloud: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6"><path d="M4.5 12h7a3 3 0 0 0 .3-6 4 4 0 0 0-7.6 1A2.5 2.5 0 0 0 4.5 12z"/></svg>',
  moon: '<svg viewBox="0 0 20 20"><path d="M14 13.5A6 6 0 0 1 8.5 4a6.5 6.5 0 1 0 5.5 9.5z" fill="currentColor"/></svg>',
  hand: '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"><path d="M5.5 8V3.2a1 1 0 0 1 2 0V7M7.5 7V2.2a1 1 0 0 1 2 0V7M9.5 7V3a1 1 0 0 1 2 0v5.5M11.5 6.5a1 1 0 0 1 2 0V10a5 5 0 0 1-5 5h-.6a4.5 4.5 0 0 1-3.6-1.8L2.4 10.6a1 1 0 0 1 1.5-1.3L5.5 11V8"/></svg>',
  block: '<svg viewBox="0 0 20 20"><path d="M10 2l8 15H2z M10 8v4M10 14v1" fill="none" stroke="currentColor" stroke-width="1.8"/></svg>',
};

export const icon = (k: string) => {
  const s = h('span', { class: 'ic', 'aria-hidden': 'true' });
  // the icons are fixed strings of this file, never loom text
  s.innerHTML = ICON[k] ?? '';
  return s;
};

const vendor = (rt?: string) => (rt === 'codex' ? 'Codex' : rt === 'claude' ? 'Claude' : '');

export class Labels {
  readonly root = new THREE.Group();
  private objects = new Map<string, { o: CSS2DObject; key: string }>();
  /** Resident tags in priority order, for decluttering. */
  private tagOrder: string[] = [];
  /** Tags speaking now, with the timer that ends their words. */
  private readonly speaking = new Map<string, number>();
  private lastDistance = 0;

  constructor(
    private readonly onPick: (t: Target) => void,
    private readonly now: () => number = Date.now,
  ) {}

  /** One label per key: made once, its content replaced only when its text changes. */
  private place(key: string, at: [number, number, number], content: string, make: () => HTMLElement) {
    const had = this.objects.get(key);
    if (had && had.key === content) {
      had.o.position.set(...at);
      return had.o;
    }
    if (had) {
      had.o.removeFromParent();
      had.o.element.remove();
    }
    const o = new CSS2DObject(make());
    o.position.set(...at);
    this.root.add(o);
    this.objects.set(key, { o, key: content });
    return o;
  }

  private button(cls: string, target: Target, label: string, ...kids: (Node | string)[]) {
    return h('button', { type: 'button', class: cls, 'aria-label': label, onclick: (e: Event) => { e.stopPropagation(); this.onPick(target); } }, ...kids);
  }

  /** Brings every label to the model and spec; `camDistance` decides which resident tags show. */
  sync(model: TownModel, spec: SceneSpec, places: Places, camDistance: number) {
    const seen = new Set<string>();
    const keep = (key: string) => seen.add(key);
    for (const d of model.districts.values()) {
      // a street with nobody home says who worked there last, and when
      const last = d.lots === 0 && d.last ? `${d.last.by ? `${d.last.by} · ` : ''}${ago(Date.parse(d.last.at) / 1000, this.now())}` : '';
      const stats = last ? `${d.shipped} shipped${d.review ? ` · ${d.review} in review` : ''}` : `${d.shipped} shipped · ${d.review} in review${d.landed ? ` · +${d.landed} today` : ''}`;
      const said = last ? `${stats}; last worked ${last.includes(' · ') ? `by ${last.replace(' · ', ', ')}` : last}` : stats;
      keep(`d:${d.id}`);
      this.place(`d:${d.id}`, [d.x, 0.6, d.z + 11.2], d.name + stats + last + d.hue, () => {
        const b = this.button(`district${last ? ' quiet' : ''}`, { kind: 'district', id: d.id }, `${d.name}: ${said}`, h('span', { class: 'name' }, d.name), h('span', { class: 'stats' }, stats), last ? h('span', { class: 'stats last' }, `last worked: ${last}`) : '');
        b.style.setProperty('--hue', d.hue);
        return b;
      });
    }
    const s = model.summary;
    const lm = (id: Extract<Target, { kind: 'place' }>['id'], title: string, value: string, at: [number, number, number], urgent = false) => {
      keep(`p:${id}`);
      this.place(`p:${id}`, at, title + value + urgent, () => this.button(`lm${urgent ? ' urgent' : ''}`, { kind: 'place', id }, `${title}: ${value}`, icon(id), h('b', {}, title), value ? h('span', { class: 'v' }, value) : ''));
    };
    lm('door', 'Your door', `${s.need_you} need you`, [places.owner.x, 12.2, places.owner.z], s.need_you > 0);
    lm('hall', 'Town hall', `${s.laws} ${s.laws === 1 ? 'law' : 'laws'}`, [places.hall.x, 13.8, places.hall.z]);
    lm('everyone', 'Everyone', 'the plaza', [0, 3.8, 3.5]);
    lm('yard', 'Workshop yard', `${s.yard} experiments`, [places.yard.x, 4.6, places.yard.z - places.yard.d / 2]);
    lm('memory', 'Memory lane', `${s.plaques} plaques`, [0, 3.2, places.memory.z + 4]);
    if (s.disk_free_gb !== undefined) lm('disk', 'Disk', `${s.disk_free_gb} GB free`, [places.waterTower.x, 13.4, places.waterTower.z], s.disk_free_gb < 5);
    // resident tags: sessions always, helpers up close; the most important first, at most MAX_TAGS
    const nodes = [...spec.residents.values()].filter((n) => n.kind === 'session' || camDistance < HELPER_TAGS_WITHIN).sort((a, b) => a.priority - b.priority).slice(0, MAX_TAGS);
    this.tagOrder = nodes.map((n) => `r:${n.id}`);
    for (const n of nodes) {
      const r = model.residents.get(n.id);
      if (!r) continue;
      const lift = n.kind === 'session' ? 3.4 : 2.6;
      const need = r.needs_you ?? 0;
      const text = `${r.name}|${r.status}|${vendor(r.runtime)}|${need}|${n.kind}`;
      keep(`r:${n.id}`);
      this.place(`r:${n.id}`, [n.x, lift, n.z], text, () =>
        this.button(`tag ${n.kind}`, { kind: 'resident', id: n.id }, `${r.name}${r.role ? `, ${r.role}` : ''}, ${r.status}${need ? `, ${need} for you` : ''}`,
          n.kind === 'session' ? h('i', { class: `dot ${r.status}` }) : '',
          h('b', {}, r.name),
          n.kind === 'session' && vendor(r.runtime) ? h('span', { class: 'v' }, vendor(r.runtime)) : '',
          need ? h('span', { class: 'need' }, icon('hand'), String(need)) : ''),
      );
    }
    // a dark house: its terminal closed with no end hook, the session intact
    for (const r of model.residents.values()) {
      if (r.kind !== 'session' || r.status !== 'dark' || !r.lot) continue;
      keep(`m:${r.id}`);
      this.place(`m:${r.id}`, [r.lot.x - 1.6, 7.4, r.lot.z - 4.75], 'moon', () => this.button('moon', { kind: 'resident', id: r.id }, `${r.name}’s house went dark`, icon('moon')));
    }
    for (const home of spec.homes.values()) {
      if (!home.bang) continue;
      keep(`b:${home.id}`);
      this.place(`b:${home.id}`, [home.x - 1.6, 8.2, home.z - 4.75], 'bang', () => this.button('bang', { kind: 'resident', id: home.id }, 'waits on you', h('span', {}, '!')));
    }
    for (const b of spec.blocks.values()) {
      const v = model.blocks.get(b.id);
      if (!v) continue;
      keep(`k:${b.id}`);
      this.place(`k:${b.id}`, [b.x, 1.6, b.z], blockText(v), () => this.button(`chip block ${v.severity}`, { kind: 'block', id: b.id }, v.title, icon(v.kind === 'ci' ? 'cloud' : v.kind === 'disk' ? 'disk' : 'block'), h('span', {}, v.title), v.clears[0] ? h('span', { class: 'act' }, v.clears[0].label) : ''));
    }
    for (const [key, { o }] of this.objects)
      if (!seen.has(key)) {
        o.removeFromParent();
        o.element.remove();
        this.objects.delete(key);
      }
  }

  /** Lays the labels out so none covers another (see `declutter.ts`), and shrinks roadblock chips to their icon
   *  from city distance. It reads the laid-out boxes. */
  declutter(camDistance: number) {
    this.lastDistance = camDistance;
    const far = camDistance > FAR_LABELS_M;
    const items: Item[] = [];
    const els = new Map<string, HTMLElement>();
    const order = new Map(this.tagOrder.map((k, i) => [k, i]));
    const byKind: Record<Item['kind'], { key: string; el: HTMLElement }[]> = { fixed: [], name: [], chip: [] };
    for (const [key, { o }] of this.objects) {
      const el = o.element;
      if (el.style.display === 'none') continue;
      if (el.classList.contains('block')) el.classList.toggle('mini', far);
      el.classList.remove('gone', 'led');
      el.style.translate = '';
      const kind: Item['kind'] = key.startsWith('r:') ? 'name' : key.startsWith('d:') || key.startsWith('p:') ? 'fixed' : 'chip';
      byKind[kind].push({ key, el });
    }
    // who is speaking now wins its place: its words must show
    const speaking = (k: string) => (this.speaking.has(k) ? 0 : 1);
    byKind.name.sort((a, b) => speaking(a.key) - speaking(b.key) || (order.get(a.key) ?? 0) - (order.get(b.key) ?? 0));
    for (const kind of ['fixed', 'name', 'chip'] as const)
      for (const { key, el } of byKind[kind]) {
        const r = el.getBoundingClientRect();
        if (!r.width) continue;
        items.push({ id: key, kind, rect: r });
        els.set(key, el);
      }
    const covers = coversOf(els.values().next().value);
    for (const [key, p] of declutter(items)) {
      const el = els.get(key)!;
      const r = items.find((i) => i.id === key)!.rect;
      const at = { left: r.left + p.dx, right: r.right + p.dx, top: r.top + p.dy, bottom: r.bottom + p.dy };
      // a label under the glass (the card, the tools, the bars) hides rather than show through it
      if (p.hidden || covers.some((c) => overlaps(at, c))) el.classList.add('gone');
      else if (p.led) {
        el.style.translate = `${p.dx}px ${p.dy}px`;
        // the leader runs from the chip back to where it belongs
        el.style.setProperty('--ll', `${p.lead}px`);
        el.style.setProperty('--la', `${p.angle}rad`);
        el.classList.add('led');
      }
    }
  }

  /** Moves resident `id`'s tag over its walking body. */
  follow(id: string, x: number, z: number) {
    const o = this.objects.get(`r:${id}`)?.o;
    if (o) o.position.set(x, o.position.y, z);
  }

  /** A speech bubble over a resident's name for a few seconds, drawn by the page, not the GPU: no frame is asked
   *  for. False when the resident's tag is not on screen. */
  say(id: string, text: string, ms = BUBBLE_MS): boolean {
    const key = `r:${id}`;
    const tag = this.objects.get(key)?.o.element;
    if (!tag?.isConnected || tag.style.display === 'none') return false;
    const r = tag.getBoundingClientRect();
    if (r.right < 0 || r.bottom < 0 || r.left > innerWidth || r.top > innerHeight) return false;
    tag.querySelector('.say-bubble')?.remove();
    const b = h('span', { class: 'say-bubble', 'aria-hidden': 'true' }, text);
    tag.append(b);
    // a tag another hid comes forward while it speaks
    clearTimeout(this.speaking.get(key));
    this.speaking.set(
      key,
      window.setTimeout(() => {
        b.remove();
        this.speaking.delete(key);
      }, ms),
    );
    if (tag.classList.contains('gone')) this.declutter(this.lastDistance);
    return true;
  }

  dispose() {
    for (const t of this.speaking.values()) clearTimeout(t);
    for (const { o } of this.objects.values()) o.element.remove();
    this.objects.clear();
  }
}

/** The town's glass parts on screen now, open ones only. */
function coversOf(el: HTMLElement | undefined): Box[] {
  const town = el?.closest('.town');
  if (!town) return [];
  return [...town.querySelectorAll<HTMLElement>('.glass')].filter((g) => !g.hidden && g.offsetParent !== null).map((g) => g.getBoundingClientRect()).filter((r) => r.width > 0 && r.height > 0);
}

const overlaps = (a: Box, b: Box) => a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;

const blockText = (b: BlockView) => `${b.title}|${b.severity}|${b.clears[0]?.label ?? ''}`;
