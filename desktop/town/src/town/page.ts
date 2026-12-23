// The town page: the top bar with loom's numbers, the 3D town, the side card, the view bar, the `/` command bar,
// and the accessible tree that doubles as the list view (the whole page without WebGL). It reads the town with a
// snapshot, then one `town.next` at a time; it stops reading and drawing while hidden.
import { h } from '../dom';
import { cardFor } from './card';
import type { Target } from './labels';
import { TownModel } from './model';
import type { LookName } from './look';
import type { TownStage, View } from './stage';
import { explainTown, type TownTransport } from './transport';
import { TownTree } from './tree';
import type { Clear, Cue, ResidentView, TownDelta } from './types';

export interface TownPageOptions {
  transport: TownTransport;
  night: boolean;
  reduced: boolean;
  /** Keep frames readable for screenshots. */
  capture?: boolean;
  /** Makes the 3D stage; null (or a throw) means no WebGL, so the page is the list. */
  stage: (host: HTMLElement, hooks: StageHooks) => TownStage | null;
  /** Steps inside a home: the office of that session. */
  inside?: (r: ResidentView, host: HTMLElement) => () => void;
  /** An owner action from a roadblock's card. */
  clear?: (c: Clear) => void;
}

export interface StageHooks {
  /** The look the owner chose last time. */
  look: LookName;
  onPick(t: Target): void;
  onDrop(resident: string, district: string, x: number, z: number): void;
  onCarry(carrying: boolean): void;
}

/** A drag holds loom's own moves for at most this long. */
export const CARRY_MAX_MS = 10 * 60_000;
/** Needs-you changes are spoken at most this often. */
export const SAY_NEEDS_MS = 10_000;
const TOAST_MS = 4_200;

const LOOK_KEY = 'loom.town.look';

/** The look the owner chose, Blocks unless they picked Smooth. Storage may be off in a web view. */
export function savedLook(): LookName {
  try {
    return localStorage.getItem(LOOK_KEY) === 'smooth' ? 'smooth' : 'blocks';
  } catch {
    return 'blocks';
  }
}

function saveLook(name: LookName) {
  try {
    localStorage.setItem(LOOK_KEY, name);
  } catch {
    // the choice lasts for this page only
  }
}

export class TownPage {
  readonly el: HTMLDivElement;
  model: TownModel | null = null;
  stage: TownStage | null = null;
  private tree: TownTree;
  private running = false;
  private hidden = false;
  private frame = 0;
  private carryTimer = 0;
  private toastTimer = 0;
  private pick: Target | null = null;
  private lastSaid = 0;
  private saidNeeds = -1;
  private leaveInside: (() => void) | null = null;
  private list = false;
  private parts = {
    top: h('header', { class: 'glass top-bar' }),
    tools: h('div', { class: 'glass tools', role: 'toolbar', 'aria-label': 'Town' }),
    panel: h('aside', { class: 'glass panel', 'aria-live': 'off' }),
    bar: h('footer', { class: 'glass view-bar' }),
    toast: h('div', { class: 'glass toast', role: 'status' }),
    live: h('div', { class: 'sr', 'aria-live': 'polite' }),
    error: h('div', { class: 'error-slot', role: 'alert' }),
    command: h('div', { class: 'command', hidden: true }),
    host: h('div', { class: 'stage-host' }),
    inside: h('div', { class: 'inside', hidden: true }),
  };

  constructor(
    target: HTMLElement,
    private readonly opts: TownPageOptions,
  ) {
    this.night = opts.night;
    this.calm = opts.reduced;
    this.tree = new TownTree({
      select: (kind, id) => this.select({ kind, id } as Target, true),
      move: (r, d, x, z) => void this.drop(r, d, x, z),
      say: (t) => this.say(t),
    });
    const p = this.parts;
    this.el = h('div', { class: `town${opts.night ? ' night' : ''}` }, p.host, p.top, p.tools, this.tree.el, p.panel, p.bar, p.toast, p.live, p.error, p.command, p.inside);
    target.append(this.el);
    try {
      this.stage = opts.stage(p.host, { look: savedLook(), onPick: (t) => this.select(t, false), onDrop: (r, d, x, z) => void this.drop(r, d, x, z), onCarry: (c) => this.carry(c) });
    } catch {
      this.stage = null;
    }
    // without WebGL the list is the town
    if (!this.stage) this.setList(true);
    this.renderTools();
    document.addEventListener('keydown', this.onKey);
    window.addEventListener('resize', this.onResize);
    document.addEventListener('visibilitychange', this.onVisibility);
    this.hidden = document.visibilityState === 'hidden';
    void this.start();
  }

  private async start() {
    try {
      this.model = new TownModel(await this.opts.transport.snapshot());
    } catch (e) {
      return this.fail(e);
    }
    this.show();
    this.run();
  }

  /** Draws and reads while shown. */
  private run() {
    if (this.running || this.hidden || !this.model) return;
    this.running = true;
    void this.pull();
    if (this.stage) this.frame = requestAnimationFrame(this.loop);
  }

  private pause() {
    this.running = false;
    cancelAnimationFrame(this.frame);
    this.frame = 0;
  }

  private readonly loop = (now: number) => {
    if (!this.running) return;
    this.stage?.tick(now);
    this.frame = requestAnimationFrame(this.loop);
  };

  private pulls = 0;

  private async pull() {
    // one reader at a time: a reader from before a pause stops when it wakes
    const mine = ++this.pulls;
    while (this.running && this.model && mine === this.pulls) {
      let d: TownDelta;
      try {
        d = await this.opts.transport.next(this.model.cursor);
      } catch (e) {
        this.running = false;
        return this.fail(e);
      }
      // a delta that lands while hidden is dropped; the cursor stays, so it is asked for again
      if (!this.running || mine !== this.pulls) return;
      this.applyDelta(d);
    }
  }

  /** Applies a delta from the feed and redraws what changed. */
  applyDelta(d: TownDelta) {
    const m = this.model;
    if (!m) return;
    const got = m.apply(d);
    for (const c of got.cues) this.cue(c);
    if (got.changed) this.show();
  }

  private show() {
    const m = this.model!;
    this.stage?.setModel(m);
    this.tree.sync(m);
    this.renderTop();
    this.renderBar();
    if (this.pick) this.renderCard();
    this.el.dataset.ready = 'true';
    // a change to who needs the owner is spoken, at most once per SAY_NEEDS_MS
    const need = m.summary.need_you,
      now = performance.now();
    if (this.saidNeeds < 0) this.saidNeeds = need;
    else if (need !== this.saidNeeds && now - this.lastSaid >= SAY_NEEDS_MS) {
      this.lastSaid = now;
      this.saidNeeds = need;
      this.say(`${need} need you`);
    }
  }

  private renderTop() {
    const m = this.model!,
      s = m.summary;
    const storm = [...m.blocks.values()].some((b) => b.kind === 'disk' && b.severity === 'stops');
    const clouds = [...m.blocks.values()].filter((b) => b.kind === 'ci').length;
    const weather = storm ? `Storm${s.disk_free_gb !== undefined ? ` · disk ${s.disk_free_gb} GB` : ''}` : clouds ? `Clear · ${clouds} ${clouds === 1 ? 'cloud' : 'clouds'}` : `Clear${s.disk_free_gb !== undefined ? ` · disk ${s.disk_free_gb} GB` : ''}`;
    this.parts.top.replaceChildren(
      h('h1', {}, h('i', { 'aria-hidden': 'true' }), 'loom town'),
      h('span', { class: 'muted num' }, m.clock),
      h('span', { class: 'sep', 'aria-hidden': 'true' }),
      h('span', { class: `wx${storm ? ' storm' : ''}` }, weather),
      h('span', { class: 'muted' }, `${s.homes} homes · ${s.helpers} helpers`),
      h('button', { type: 'button', class: 'needpill', onclick: () => this.select({ kind: 'place', id: 'door' }, true) }, `${s.need_you} need you`),
    );
  }

  private renderTools() {
    const t = this.parts.tools;
    const toggle = (label: string, title: string, on: boolean, fn: () => void) => h('button', { type: 'button', class: 'btn', title, 'aria-pressed': on ? 'true' : 'false', onclick: fn }, label);
    t.replaceChildren(
      toggle('Night', 'Night lamps on or off', this.night, () => this.setLook(!this.night, this.calm)),
      toggle('Calm', 'No flying or bouncing: views jump', this.calm, () => this.setLook(this.night, !this.calm)),
      this.stage ? toggle('List', 'The town as a list', this.list, () => this.setList(!this.list)) : '',
    );
  }

  night: boolean;
  calm: boolean;

  setLook(night: boolean, reduced: boolean) {
    this.night = night;
    this.calm = reduced;
    this.el.classList.toggle('night', night);
    this.stage?.setLook(night, reduced);
    this.renderTools();
  }

  private setList(on: boolean) {
    this.list = on || !this.stage;
    this.el.classList.toggle('listing', this.list);
    this.renderTools();
  }

  private renderBar() {
    const v = this.stage?.view ?? { kind: 'city' };
    const m = this.model!;
    const path: (Node | string)[] = [h('b', {}, 'Town')];
    if (v.kind === 'district') path.push(' › ', h('b', {}, m.districts.get(v.id)?.name ?? v.id));
    if (v.kind === 'home') {
      const r = m.residents.get(v.id);
      path.push(' › ', m.districts.get(r?.district ?? '')?.name ?? '', ' › ', h('b', {}, r ? `${r.name}’s ${r.kind === 'helper' ? 'stall' : 'home'}` : v.id));
    }
    const zoom = (label: string, key: string, kind: View['kind'], go: () => void) => h('button', { type: 'button', 'aria-pressed': v.kind === kind ? 'true' : 'false', onclick: go }, label, ' ', h('kbd', {}, key));
    this.parts.bar.replaceChildren(
      h('span', { class: 'c' }, ...path),
      this.stage ? h('span', { class: 'zoom', role: 'group', 'aria-label': 'Zoom' }, zoom('City', '1', 'city', () => this.go(1)), zoom('Street', '2', 'district', () => this.go(2)), zoom('Home', '3', 'home', () => this.go(3))) : '',
      h('span', { class: 'tert' }, 'Click anyone to talk · drag a home to move it · ', h('kbd', {}, '⌘K'), ' find and settings'),
    );
  }

  /** The three zoom levels; Street and Home follow what is selected. */
  private go(level: 1 | 2 | 3) {
    const s = this.stage,
      m = this.model;
    if (!s || !m) return;
    const sel = this.pick?.kind === 'resident' ? m.residents.get(this.pick.id) : undefined;
    const district = sel?.district ?? (this.pick?.kind === 'district' ? this.pick.id : [...m.districts.keys()][0]);
    const home = sel ?? m.homesIn(district)[0];
    if (level === 1) s.go({ kind: 'city' });
    else if (level === 2 && district) s.go({ kind: 'district', id: district });
    else if (level === 3 && home) s.go({ kind: 'home', id: home.id });
    this.renderBar();
  }

  /** Selects something: its card opens, and the camera goes to it when `fly`. */
  select(t: Target, fly: boolean) {
    this.pick = t;
    const s = this.stage,
      m = this.model;
    if (s && m) {
      s.selected = t.kind === 'resident' ? t.id : null;
      if (t.kind === 'resident') s.go({ kind: 'home', id: t.id });
      else if (t.kind === 'district') s.go({ kind: 'district', id: t.id });
      else if (t.kind === 'place' && fly) s.go({ kind: 'place', id: t.id });
      else if (t.kind === 'block') {
        const d = m.blocks.get(t.id)?.district;
        if (d && fly) s.go({ kind: 'district', id: d });
      }
      s.setModel(m);
      this.renderBar();
    }
    this.renderCard();
  }

  private renderCard() {
    const m = this.model;
    const card = m && this.pick ? cardFor(m, this.pick, {
      pick: (t) => this.select(t, true),
      talk: (r) => this.opts.transport.open(r.id),
      inside: (r) => this.enter(r),
      unpin: (r) => void this.unpin(r),
      clear: (c) => this.opts.clear?.(c),
      close: () => this.closeCard(),
    }) : null;
    this.parts.panel.replaceChildren(...(card ? [card] : []));
    this.parts.panel.classList.toggle('open', !!card);
  }

  private closeCard() {
    this.pick = null;
    if (this.stage) {
      this.stage.selected = null;
      if (this.model) this.stage.setModel(this.model);
    }
    this.renderCard();
  }

  /** Steps into a home: the office of its session, over the town, until Esc or Back. */
  private enter(r: ResidentView) {
    if (!this.opts.inside) return;
    const host = this.parts.inside;
    host.hidden = false;
    const back = h('button', { type: 'button', class: 'glass btn back', onclick: () => this.leave() }, '‹ Town');
    host.replaceChildren(back);
    this.pause();
    this.leaveInside = this.opts.inside(r, host);
    back.focus();
  }

  private leave() {
    this.leaveInside?.();
    this.leaveInside = null;
    this.parts.inside.hidden = true;
    this.parts.inside.replaceChildren();
    this.run();
    this.stage?.invalidate();
  }

  private carry(on: boolean) {
    clearTimeout(this.carryTimer);
    if (on) {
      void this.opts.transport.hold(CARRY_MAX_MS / 1000).catch(() => {});
      // a drag left open (a lost pointer) ends by itself; loom's hold ends at the same time
      this.carryTimer = window.setTimeout(() => this.stage?.cancelCarry(), CARRY_MAX_MS);
      this.toast('Drop the home on a lot of its street. Esc cancels.');
    }
  }

  private async drop(resident: string, district: string, x: number, z: number) {
    const m = this.model;
    const r = m?.residents.get(resident);
    try {
      await this.opts.transport.pin(resident, district, x, z);
      this.say(`${r?.name ?? 'The home'} moved. Loom keeps it there.`);
      this.toast(`${r?.name ?? 'The home'} moved. Loom keeps it there until you let it place it.`);
    } catch (e) {
      this.toast(explainTown(e));
    } finally {
      void this.opts.transport.hold(1).catch(() => {});
    }
  }

  private async unpin(r: ResidentView) {
    try {
      await this.opts.transport.unpin(r.id);
      this.toast(`Loom places ${r.name}’s home again.`);
    } catch (e) {
      this.toast(explainTown(e));
    }
  }

  private cue(c: Cue) {
    const m = this.model!;
    const name = (id: string) => m.residents.get(id)?.name ?? id;
    if (c.k === 'talk') this.toast(`${name(c.from)} → ${name(c.to)}: ${c.text}`);
    else if (c.k === 'ring') this.toast(`${name(c.from)} rings your door: ${c.text}`);
    else if (c.k === 'shipped') this.toast(`${name(c.who)} shipped ${c.pr}`);
    else if (c.k === 'cleared') this.toast(`${name(c.by)} cleared a roadblock`);
  }

  private toast(text: string) {
    const t = this.parts.toast;
    t.textContent = text;
    t.classList.add('on');
    clearTimeout(this.toastTimer);
    this.toastTimer = window.setTimeout(() => t.classList.remove('on'), TOAST_MS);
  }

  private say(text: string) {
    this.parts.live.textContent = text;
  }

  private fail(e: unknown) {
    this.parts.error.replaceChildren(h('div', { class: 'glass error' }, explainTown(e)));
  }

  /** The `/` bar: a name, a district or a place, then Enter. */
  private openCommand() {
    const m = this.model;
    if (!m) return;
    const c = this.parts.command;
    const input = h('input', { type: 'search', 'aria-label': 'Find a resident, district or place', placeholder: 'Find a resident, district or place' }) as HTMLInputElement;
    const out = h('ul', { role: 'listbox' });
    const blocks = (this.stage?.lookName ?? 'blocks') === 'blocks';
    const all: ({ label: string; sub: string; t: Target } | { label: string; sub: string; run: () => void })[] = [
      ...(this.stage ? [{ label: 'Look: Blocks / Smooth', sub: blocks ? 'now Blocks' : 'now Smooth', run: () => this.useLook(blocks ? 'smooth' : 'blocks') }] : []),
      ...[...m.residents.values()].map((r) => ({ label: r.name, sub: r.kind === 'helper' ? `${r.role ?? 'helper'} of ${m.residents.get(r.parent ?? '')?.name ?? ''}` : m.districts.get(r.district)?.name ?? '', t: { kind: 'resident', id: r.id } as Target })),
      ...[...m.districts.values()].map((d) => ({ label: d.name, sub: 'district', t: { kind: 'district', id: d.id } as Target })),
      ...(['door', 'hall', 'everyone', 'ideas', 'yard', 'memory'] as const).map((id) => ({ label: { door: 'Your door', hall: 'Town hall', everyone: 'Everyone', ideas: 'Idea board', yard: 'Workshop yard', memory: 'Memory lane' }[id], sub: 'place', t: { kind: 'place', id } as Target })),
    ];
    let shown = all.slice(0, 8);
    const draw = () => {
      const q = input.value.trim().toLowerCase();
      shown = (q ? all.filter((x) => x.label.toLowerCase().includes(q)) : all).slice(0, 8);
      out.replaceChildren(...shown.map((x, i) => h('li', { role: 'option', 'aria-selected': i === 0 ? 'true' : 'false', onclick: () => pick(x) }, h('b', {}, x.label), ' ', h('span', { class: 'tert' }, x.sub))));
    };
    const pick = (x: (typeof all)[number]) => {
      this.closeCommand();
      if ('run' in x) x.run();
      else this.select(x.t, true);
    };
    input.addEventListener('input', draw);
    input.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && shown[0]) pick(shown[0]);
      else if (e.key === 'Escape') this.closeCommand();
      else return;
      e.preventDefault();
      e.stopPropagation();
    });
    c.replaceChildren(h('div', { class: 'glass palette' }, input, out));
    c.hidden = false;
    draw();
    input.focus();
  }

  /** Switches the town's look and remembers it for next time. */
  useLook(name: LookName) {
    this.stage?.useLook(name);
    saveLook(name);
    this.toast(name === 'blocks' ? 'Look: Blocks' : 'Look: Smooth');
  }

  private closeCommand() {
    this.parts.command.hidden = true;
    this.parts.command.replaceChildren();
  }

  private readonly onKey = (e: KeyboardEvent) => {
    const typing = e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement;
    if (typing || this.tree.movingNow || this.leaveInside && e.key !== 'Escape') return;
    if (e.key === 'Escape') {
      if (this.leaveInside) return this.leave();
      if (this.stage?.carrying) return this.stage.cancelCarry();
      if (!this.parts.command.hidden) return this.closeCommand();
      return this.closeCard();
    }
    if (this.tree.el.contains(e.target as Node)) return;
    if (e.key === '/' || (e.key === 'k' && (e.metaKey || e.ctrlKey))) {
      e.preventDefault();
      this.openCommand();
    } else if (e.key === '1' || e.key === '2' || e.key === '3') this.go(Number(e.key) as 1 | 2 | 3);
  };

  private readonly onResize = () => this.stage?.resize();
  private readonly onVisibility = () => this.setHidden(document.visibilityState === 'hidden');

  /** The app hides the page (another page shows, the window minimises): no reads, no frames. */
  setHidden(hidden: boolean) {
    this.hidden = hidden;
    if (hidden) {
      this.pause();
      this.stage?.cancelCarry();
    } else this.run();
  }

  dispose() {
    this.pause();
    clearTimeout(this.carryTimer);
    clearTimeout(this.toastTimer);
    this.leaveInside?.();
    document.removeEventListener('keydown', this.onKey);
    window.removeEventListener('resize', this.onResize);
    document.removeEventListener('visibilitychange', this.onVisibility);
    this.stage?.dispose();
    this.el.remove();
  }
}
