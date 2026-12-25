// The town as an accessible tree, from the same model the scene draws: districts, their homes, each home's
// helpers, then the shared places. It is VoiceOver's way through the town and, shown, the list view (the only
// view without WebGL). Keys: arrows move and open, Enter selects, M moves a home (arrows pick a lot, Enter drops,
// Esc cancels), B jumps to the next roadblock.
import { h } from '../dom';
import { when } from './clock';
import { lotsOf } from './layout';
import type { TownModel } from './model';
import type { ResidentView } from './types';

export interface TreeActions {
  select(kind: 'resident' | 'district' | 'block' | 'place', id: string): void;
  /** Pin a session's home on a lot of its district. */
  move(resident: string, district: string, x: number, z: number): void;
  /** Live-region words for a keyboard move. */
  say(text: string): void;
}

const STATUS: Record<string, string> = { busy: 'busy', idle: 'idle', resting: 'resting', waiting: 'waiting', limited: 'at its limit', dark: 'house dark, terminal closed', parked: 'parked' };

/** A resident's line for a screen reader; every number is loom's. */
export function residentLabel(r: ResidentView, helpers: number): string {
  const parts = [r.name];
  if (r.role) parts.push(r.role);
  if (r.runtime) parts.push(r.runtime === 'codex' ? 'Codex' : r.runtime === 'claude' ? 'Claude' : r.runtime);
  parts.push(STATUS[r.status] ?? r.status);
  if (r.action) parts.push(r.action);
  if (r.needs_you) parts.push(`${r.needs_you} ${r.needs_you === 1 ? 'question waits' : 'questions wait'} on you`);
  if (r.letters) parts.push(`${r.letters} ${r.letters === 1 ? 'letter' : 'letters'}`);
  if (r.kind === 'session') parts.push(`${helpers} ${helpers === 1 ? 'helper' : 'helpers'}`);
  if (r.lot?.pinned) parts.push('pinned by you');
  return parts.join(', ');
}

/** One row the tree wants: what it says and its rows below. */
interface Row {
  key: string;
  label: string;
  text: string;
  level: number;
  kids: Row[];
}

const row = (key: string, label: string, text: string, kids: Row[], level: number): Row => ({ key, label, text, kids, level });

export class TownTree {
  readonly el = h('nav', { class: 'town-tree', 'aria-label': 'The town' });
  private list = h('ul', { role: 'tree', 'aria-label': 'Districts, homes and places' });
  private moving: { id: string; district: string; lot: number } | null = null;
  private focusKey: string | null = null;
  private shape = '';
  private blockAt = 0;
  /** The rows on screen by key, kept across changes so a branch stays open and focus stays put. */
  private rows = new Map<string, HTMLElement>();
  model: TownModel | null = null;

  constructor(private readonly act: TreeActions) {
    this.el.append(this.list);
    this.list.addEventListener('keydown', (e) => this.key(e));
  }

  /** No town to list yet: one line saying why. */
  notice(text: string) {
    this.shape = '';
    this.rows.clear();
    this.list.replaceChildren(h('li', { role: 'none', class: 'notice' }, h('p', { role: 'status' }, text)));
  }

  /** Brings the tree to the model when it changed, touching only the rows that did; keeps the focused item. */
  sync(model: TownModel) {
    this.model = model;
    const shape = `${model.version}`;
    if (shape === this.shape) return;
    this.shape = shape;
    const had = this.focusKey ?? (document.activeElement as HTMLElement | null)?.dataset?.key ?? null;
    const top: Row[] = [];
    for (const d of [...model.districts.values()].sort((a, b) => a.name.localeCompare(b.name))) {
      const homes = model.homesIn(d.id);
      const kids = homes.map((r) => {
        const helpers = model.helpersOf(r.id);
        return row(`resident:${r.id}`, residentLabel(r, helpers.length), r.name, helpers.map((x) => row(`resident:${x.id}`, residentLabel(x, 0), x.name, [], 3)), 2);
      });
      top.push(row(`district:${d.id}`, `${d.name} district, ${d.shipped} shipped this month, ${d.review} in review${d.landed ? `, ${d.landed} landed overnight` : ''}, ${homes.length} ${homes.length === 1 ? 'home' : 'homes'}`, d.name, kids, 1));
    }
    const s = model.summary;
    const places: [string, string, string][] = [
      ['door', 'Your door', `${s.need_you} need you`],
      ['hall', 'Town hall', `${s.laws} laws`],
      ['yard', 'Workshop yard', `${s.yard} experiments`],
      ['memory', 'Memory lane', `${s.plaques} plaques`],
    ];
    if (s.disk_free_gb !== undefined) places.push(['disk', 'Disk', `${s.disk_free_gb} GB free`]);
    const blocks = [...model.blocks.values()].map((b) => row(`block:${b.id}`, `Roadblock: ${b.title}, since ${when(b.since)}, ${b.severity === 'stops' ? 'stops' : 'slows'} ${b.blast.residents} ${b.blast.residents === 1 ? 'resident' : 'residents'}`, b.title, [], 2));
    if (blocks.length) top.push(row('group:blocks', `Roadblocks, ${blocks.length}`, 'Roadblocks', blocks, 1));
    top.push(row('group:places', 'Places', 'Places', places.map(([id, name, v]) => row(`place:${id}`, `${name}, ${v}`, name, [], 2)), 1));
    if (this.list.querySelector(':scope > .notice')) this.list.replaceChildren();
    this.place(this.list, top);
    const items = this.items();
    const keep = items.find((i) => i.dataset.key === had) ?? items[0];
    items.forEach((i) => (i.tabIndex = i === keep ? 0 : -1));
    if (had && keep && this.el.contains(document.activeElement)) keep.focus();
  }

  /** Puts `wanted` under `parent` in order, reusing each row by key and changing only what differs. */
  private place(parent: HTMLElement, wanted: Row[]) {
    wanted.forEach((w, i) => {
      const li = this.rows.get(w.key) ?? this.item(w);
      if (li.getAttribute('aria-label') !== w.label) li.setAttribute('aria-label', w.label);
      const text = li.firstElementChild as HTMLElement;
      if (text.textContent !== w.text) text.textContent = w.text;
      let group = li.querySelector<HTMLElement>(':scope > ul');
      if (w.kids.length) {
        if (!group) {
          li.setAttribute('aria-expanded', w.level === 1 ? 'true' : 'false');
          li.append((group = h('ul', { role: 'group' })));
        }
        this.place(group, w.kids);
      } else if (group) {
        this.drop(group);
        group.remove();
        li.removeAttribute('aria-expanded');
      }
      if (parent.children[i] !== li) parent.insertBefore(li, parent.children[i] ?? null);
    });
    while (parent.children.length > wanted.length) {
      const gone = parent.lastElementChild as HTMLElement;
      this.drop(gone);
      gone.remove();
    }
  }

  /** Forgets the rows in `el`, itself included. */
  private drop(el: HTMLElement) {
    for (const li of [el, ...el.querySelectorAll<HTMLElement>('[role=treeitem]')]) if (li.dataset.key && this.rows.get(li.dataset.key) === li) this.rows.delete(li.dataset.key);
  }

  private item(w: Row): HTMLElement {
    const li = h('li', { role: 'treeitem', 'aria-label': w.label, 'aria-level': w.level, tabindex: -1, 'data-key': w.key }, h('span', { class: 'row' }, w.text));
    li.addEventListener('click', (e) => {
      e.stopPropagation();
      this.focus(li);
      this.choose(li);
    });
    this.rows.set(w.key, li);
    return li;
  }

  /** The tree items a user can reach now (inside open branches), in order. */
  private items(): HTMLElement[] {
    return [...this.list.querySelectorAll<HTMLElement>('[role=treeitem]')].filter((li) => {
      for (let p = li.parentElement?.closest('[role=treeitem]'); p; p = p.parentElement?.closest('[role=treeitem]')) if (p.getAttribute('aria-expanded') === 'false') return false;
      return true;
    });
  }

  private focus(li: HTMLElement) {
    for (const i of this.list.querySelectorAll<HTMLElement>('[role=treeitem]')) i.tabIndex = -1;
    li.tabIndex = 0;
    li.focus();
    this.focusKey = li.dataset.key ?? null;
  }

  /** Focuses the item for `key`, opening its branch. */
  reveal(key: string) {
    const li = this.list.querySelector<HTMLElement>(`[data-key="${CSS.escape(key)}"]`);
    if (!li) return;
    for (let p = li.parentElement?.closest<HTMLElement>('[role=treeitem]'); p; p = p.parentElement?.closest<HTMLElement>('[role=treeitem]')) p.setAttribute('aria-expanded', 'true');
    this.focus(li);
  }

  private choose(li: HTMLElement) {
    const key = li.dataset.key!;
    const [kind, id] = [key.slice(0, key.indexOf(':')), key.slice(key.indexOf(':') + 1)];
    if (kind === 'group') {
      li.setAttribute('aria-expanded', li.getAttribute('aria-expanded') === 'true' ? 'false' : 'true');
      return;
    }
    this.act.select(kind as 'resident', id);
  }

  private key(e: KeyboardEvent) {
    const li = (e.target as HTMLElement).closest<HTMLElement>('[role=treeitem]');
    if (!li) return;
    if (this.moving) return this.moveKey(e);
    const items = this.items(),
      at = items.indexOf(li);
    const open = li.getAttribute('aria-expanded');
    let next: HTMLElement | undefined;
    switch (e.key) {
      case 'ArrowDown':
        next = items[at + 1];
        break;
      case 'ArrowUp':
        next = items[at - 1];
        break;
      case 'Home':
        next = items[0];
        break;
      case 'End':
        next = items[items.length - 1];
        break;
      case 'ArrowRight':
        if (open === 'false') li.setAttribute('aria-expanded', 'true');
        else if (open === 'true') next = li.querySelector<HTMLElement>('[role=treeitem]') ?? undefined;
        break;
      case 'ArrowLeft':
        if (open === 'true') li.setAttribute('aria-expanded', 'false');
        else next = li.parentElement?.closest<HTMLElement>('[role=treeitem]') ?? undefined;
        break;
      case 'Enter':
      case ' ':
        this.choose(li);
        break;
      case 'm':
      case 'M':
        this.startMove(li);
        break;
      case 'b':
      case 'B':
        this.nextBlock();
        break;
      default:
        return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (next) this.focus(next);
  }

  private startMove(li: HTMLElement) {
    const key = li.dataset.key ?? '';
    const r = key.startsWith('resident:') ? this.model?.residents.get(key.slice(9)) : undefined;
    const d = r && this.model?.districts.get(r.district);
    if (!r || r.kind !== 'session' || !r.lot || !d) return this.act.say('Only a session’s home can move: choose a home first.');
    const lots = lotsOf(d);
    const lot = lots.findIndex((l) => Math.abs(l.x - r.lot!.x) < 1);
    this.moving = { id: r.id, district: d.id, lot: Math.max(0, lot) };
    this.act.say(`Moving ${r.name}’s home in ${d.name}: lot ${this.moving.lot + 1} of ${lots.length}. Left and Right pick a lot, Enter puts it there, Escape cancels.`);
  }

  private moveKey(e: KeyboardEvent) {
    const m = this.moving!;
    const d = this.model?.districts.get(m.district);
    if (!d) return void (this.moving = null);
    const lots = lotsOf(d);
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') {
      this.moving = null;
      return this.act.say('Move cancelled.');
    }
    if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
      m.lot = Math.max(0, Math.min(lots.length - 1, m.lot + (e.key === 'ArrowLeft' ? -1 : 1)));
      const there = this.model!.homesIn(d.id).find((r) => r.id !== m.id && Math.abs(r.lot!.x - lots[m.lot].x) < 1);
      return this.act.say(`Lot ${m.lot + 1} of ${lots.length}${there ? `, swaps with ${there.name}` : ', free'}.`);
    }
    if (e.key === 'Enter') {
      const to = lots[m.lot];
      this.moving = null;
      this.act.move(m.id, d.id, to.x, to.z);
    }
  }

  private nextBlock() {
    const blocks = [...(this.model?.blocks.keys() ?? [])];
    if (!blocks.length) return this.act.say('No roadblocks.');
    const id = blocks[this.blockAt++ % blocks.length];
    this.reveal(`block:${id}`);
    this.act.select('block', id);
  }

  get movingNow() {
    return !!this.moving;
  }
}
