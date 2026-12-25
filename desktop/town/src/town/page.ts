// The town page: the top bar with loom's numbers, the 3D town, the side card, the view bar, the `/` command bar,
// and the accessible tree that doubles as the list view (the whole page without WebGL). It reads the town with a
// snapshot, then one `town.next` at a time; it stops reading and drawing while hidden.
import { h } from '../dom';
import { cardFor, residentFacts, sessionOf, type CardState, type ResidentFacts } from './card';
import { clockLine, isNightHour, skyMark } from './clock';
import type { Target } from './labels';
import { TownModel } from './model';
import type { LookName } from './look';
import type { TierName } from './pipeline';
import { DEFAULT_PREFS, nextAmbient, type Prefs } from './prefs';
import type { Ambient, CameraKey, Power, Resume, TierChoice, TownStage, View } from './stage';
import { ReadPacer } from '../pacer';
import { NEEDS_TOWN, beforeTown, explainTown, type TownTransport } from './transport';
import { TownTree } from './tree';
import { lotsOf, nearestLot } from './layout';
import { skyLine, skyOf } from './sky';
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
  /** Esc with nothing of the town's open: the app closes its own panel. */
  escape?: () => void;
  /** The owner's settings from last time, and where a change is kept (the app's preferences). */
  prefs?: Prefs;
  savePrefs?: (p: Prefs) => void;
  /** The local hour (0 to 24) and the power state at load. */
  hour?: number;
  power?: Power;
  /** The page's process died too often: it is the list, with a Reopen that asks the app to load the town again. */
  reopen?: () => void;
  /** The time now, from the device: the top bar's clock (tests fix it). */
  now?: () => Date;
  /** Hidden this long, the town lets go of its WebGL context (tests shorten it). */
  releaseAfterMs?: number;
  /** The app shows conversations in a dock beside the town: a click on a resident opens its conversation there. */
  dock?: boolean;
  /** Beside the dock: the picked resident's facts for the dock's head, or null when none is picked. */
  picked?: (facts: ResidentFacts | null) => void;
}

export interface StageHooks {
  /** The look the owner chose last time. */
  look: LookName;
  /** Night as the page decided it: the window's appearance or the hour. */
  night: boolean;
  reduced: boolean;
  tier: TierChoice;
  ambient: Ambient;
  hour: number;
  power: Power;
  onTier(picked: TierName): void;
  onPick(t: Target): void;
  onDrop(resident: string, district: string, x: number, z: number): void;
  onCarry(carrying: boolean): void;
  /** Built again after a release: the camera and tier to resume. */
  resume?: Resume;
  /** The device's time, epoch ms. */
  now?: () => number;
  /** The camera came to rest. */
  onSettle?: () => void;
}

/** The width a card covers, with its margin: the card's 360 and 16 each side. */
const CARD_COVERS = 392;
/** How often, and how many times, a speaker still walking is looked for again before its words go to a toast. */
const SPEAK_RETRY_MS = 250,
  SPEAK_TRIES = 120;

/** The keys that move the camera, by physical key, so they work on any keyboard layout. */
export const CAMERA_KEYS: Record<string, CameraKey> = {
  KeyW: 'up', ArrowUp: 'up', KeyS: 'down', ArrowDown: 'down', KeyA: 'left', ArrowLeft: 'left', KeyD: 'right', ArrowRight: 'right',
  KeyQ: 'turnLeft', KeyE: 'turnRight', Minus: 'out', Equal: 'in', NumpadSubtract: 'out', NumpadAdd: 'in',
};

/** Up and Down (and Home and End) move the focus through `root`'s buttons and fields; true when the key was used. */
export function rove(root: HTMLElement, e: KeyboardEvent): boolean {
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return false;
  const all = [...root.querySelectorAll<HTMLElement>('button:not([disabled]), a[href], textarea, input, [tabindex="0"]')].filter((x) => x.offsetParent !== null);
  if (!all.length) return false;
  const i = all.indexOf(document.activeElement as HTMLElement);
  const next = e.key === 'Home' ? 0 : e.key === 'End' ? all.length - 1 : e.key === 'ArrowDown' ? Math.min(all.length - 1, i + 1) : Math.max(0, i - 1);
  all[next].focus();
  e.preventDefault();
  return true;
}

/** A drag holds loom's own moves for at most this long. */
export const CARRY_MAX_MS = 10 * 60_000;
/** Needs-you changes are spoken at most this often. */
export const SAY_NEEDS_MS = 10_000;
/** Hidden this long (another tab, the window minimised or covered), the town frees its WebGL context and keeps the
 *  model; it builds the stage again when shown. */
export const RELEASE_AFTER_MS = 60_000;
const TOAST_MS = 4_200;
/** A failed `town.next` is shown only once it fails this many times in a row; a lone failure is just asked again. */
export const SHOW_AFTER_MISSES = 3;
/** The wait before asking again after `misses` failures in a row: 1 s, doubling, at most 30 s. */
export const retryAfter = (misses: number) => Math.min(30_000, 1000 * 2 ** Math.max(0, misses - 1));

export class TownPage {
  readonly el: HTMLDivElement;
  model: TownModel | null = null;
  stage: TownStage | null = null;
  private tree: TownTree;
  private running = false;
  // the office's pacer: one read in flight, at most two a second, a safety read every 30 s, none while paused
  private readonly pacer = new ReadPacer(() => this.read());
  private unsubscribe: (() => void) | null = null;
  private hidden = false;
  private prefs: Prefs;
  private hour: number;
  /** The owner flipped Night: the clock no longer sets it. */
  private nightByHand = false;
  /** The window's appearance is dark. */
  private dark: boolean;
  private carryTimer = 0;
  private toastTimer = 0;
  private pick: Target | null = null;
  /** What the open card fetched or the owner typed into it. */
  private desk: CardState = {};
  /** The count the door's rows were read at. */
  private needsAt = -1;
  /** `town.next` failures in a row, and the retry waiting after the last. */
  private misses = 0;
  private retry: ReturnType<typeof setTimeout> | undefined;
  private lastSaid = 0;
  private saidNeeds = -1;
  private leaveInside: (() => void) | null = null;
  private list = false;
  private power: Power;
  private releaseTimer = 0;
  /** The stage was let go while hidden: what the next one resumes, and the home whose inside showed. */
  private released: { resume: Resume; inside: ResidentView | null } | null = null;
  /** How long the last rebuild after a release took, to its first frame queued. */
  rebuildMs = 0;
  private insideOf: ResidentView | null = null;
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
    this.prefs = { ...DEFAULT_PREFS, ...opts.prefs };
    this.hour = opts.hour ?? 10.5;
    // the window's dark appearance, or the hour after dusk
    this.dark = opts.night;
    this.night = this.dark || isNightHour(this.hour);
    this.calm = opts.reduced;
    this.tree = new TownTree({
      select: (kind, id) => this.select({ kind, id } as Target, true),
      move: (r, d, x, z) => void this.drop(r, d, x, z),
      say: (t) => this.say(t),
    });
    const p = this.parts;
    this.el = h('div', { class: `town look-${this.prefs.look}${this.night ? ' night' : ''}` }, p.host, p.top, p.tools, this.tree.el, p.panel, p.bar, p.toast, p.live, p.error, p.command, p.inside);
    target.append(this.el);
    // the card slides in and out: one frame after it lands lays the words out around it again
    p.panel.addEventListener('transitionend', () => this.stage?.invalidate());
    this.power = opts.power ?? { battery: false, lowPower: false };
    this.stage = this.makeStage();
    // without WebGL the list is the town
    if (!this.stage) this.setList(true);
    if (opts.reopen) this.showStopped(opts.reopen);
    this.renderTools();
    document.addEventListener('keydown', this.onKey);
    document.addEventListener('keyup', this.onKeyUp);
    window.addEventListener('resize', this.onResize);
    document.addEventListener('visibilitychange', this.onVisibility);
    // opened hidden: the release clock starts now
    if (document.visibilityState === 'hidden') this.setHidden(true);
    void this.start();
  }

  /** The 3D stage with the page's settings now; null when WebGL is missing or fails. */
  private makeStage(resume?: Resume): TownStage | null {
    try {
      return this.opts.stage(this.parts.host, {
        look: this.prefs.look,
        night: this.night,
        reduced: this.calm,
        tier: this.prefs.tier,
        ambient: this.prefs.ambient,
        hour: this.hour,
        power: this.power,
        onTier: () => this.renderTools(),
        onPick: (t) => this.select(t, false),
        onDrop: (r, d, x, z) => void this.drop(r, d, x, z),
        onCarry: (c) => this.carry(c),
        resume,
        now: () => this.now().getTime(),
        onSettle: () => this.renderBar(),
      });
    } catch {
      return null;
    }
  }

  /** Hidden a while: the context, its buffers and textures go; the model and the camera are kept. */
  private release() {
    const stage = this.stage;
    if (!stage || !this.hidden) return;
    const inside = this.leaveInside ? this.insideOf : null;
    if (this.leaveInside) this.closeInside();
    this.released = { resume: stage.keep(), inside };
    this.stage = null;
    stage.dispose();
  }

  /** Shown again after a release: the stage is built from the kept model, where the camera was. */
  private rebuild() {
    const kept = this.released!;
    this.released = null;
    const t0 = performance.now();
    this.stage = this.makeStage(kept.resume);
    if (!this.stage) return this.setList(true);
    if (this.model) this.stage.setModel(this.model);
    if (this.pick?.kind === 'resident') this.stage.selected = this.pick.id;
    this.rebuildMs = performance.now() - t0;
    if (kept.inside) this.enter(kept.inside);
  }

  private async start() {
    try {
      this.model = new TownModel(await this.opts.transport.snapshot());
    } catch (e) {
      return this.fail(e);
    }
    this.unsubscribe = this.opts.transport.subscribe(() => this.pacer.wake());
    this.show();
    this.run();
    if (this.wantFocus) this.focus(this.wantFocus);
  }

  /** Draws and reads while shown. */
  private run() {
    // inside a home the office has the canvas and its own feed; the town reads again when it comes back
    if (this.running || this.hidden || !this.model || this.leaveInside) return;
    this.running = true;
    this.pacer.start();
    // shown again: catch up at once (wakes while hidden were dropped)
    this.pacer.wake();
    // the stage draws on its own schedule, and only when something changed or moves
    this.stage?.pause(false);
  }

  private pause() {
    clearTimeout(this.retry);
    this.running = false;
    this.pacer.stop();
    this.stage?.pause(true);
  }

  /** One `town.next`: the pacer asks only on a wake, one at a time, at most twice a second. */
  private async read() {
    const m = this.model;
    if (!m) return;
    let d: TownDelta;
    try {
      d = await this.opts.transport.next(m.cursor);
    } catch (e) {
      // a loom from before the town is news, not asked again; any other failure is asked again, further apart each time
      if (beforeTown(e)) {
        this.running = false;
        this.pacer.stop();
        this.fail(e);
        return;
      }
      this.misses++;
      if (this.misses >= SHOW_AFTER_MISSES) this.fail(e);
      clearTimeout(this.retry);
      this.retry = setTimeout(() => this.pacer.wake(), retryAfter(this.misses));
      return;
    }
    if (this.misses) {
      this.misses = 0;
      this.parts.error.replaceChildren();
    }
    // a delta that lands while hidden is dropped; the cursor stays, so it is asked for again
    if (this.running && this.model === m) this.applyDelta(d);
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
    if (this.pick?.kind === 'place' && this.pick.id === 'door' && m.summary.need_you !== this.needsAt) this.readNeeds();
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

  private topKey = '';
  private barKey = '';

  private renderTop() {
    const m = this.model!,
      s = m.summary;
    const sky = skyOf(m);
    const storm = !!sky.storm,
      clouds = sky.rain.length;
    const weather = skyLine(sky, s.disk_free_gb);
    const mark = skyMark({ storm, clouds, night: this.night, hour: this.hour });
    const clock = clockLine(this.now());
    // the bar is built again only when what it says changed, so a delta leaves it (and any focus in it) alone
    const key = [clock, weather, mark, storm, s.homes, s.helpers, s.need_you].join('|');
    if (key === this.topKey) return;
    this.topKey = key;
    this.parts.top.replaceChildren(
      h('h1', {}, h('i', { 'aria-hidden': 'true' }), 'loom town'),
      h('span', { class: 'muted num' }, clock),
      h('span', { class: 'sep', 'aria-hidden': 'true' }),
      h('span', { class: `wx${storm ? ' storm' : ''}`, 'data-sky': mark }, h('i', { class: `sky sky-${mark}`, 'aria-hidden': 'true' }), weather),
      h('span', { class: 'muted' }, `${s.homes} homes · ${s.helpers} helpers`),
      h('button', { type: 'button', class: 'needpill', onclick: () => this.select({ kind: 'place', id: 'door' }, true) }, `${s.need_you} need you`),
    );
  }

  private renderTools() {
    const t = this.parts.tools;
    if (this.stage) this.el.dataset.tier = this.stage.tierName;
    const toggle = (label: string, title: string, on: boolean, fn: () => void) => h('button', { type: 'button', class: 'btn', title, 'aria-pressed': on ? 'true' : 'false', onclick: fn }, label);
    t.replaceChildren(
      toggle('Night', 'Night lamps on or off', this.night, () => {
        this.nightByHand = true;
        this.setLook(!this.night, this.calm);
      }),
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
    if (this.model) this.renderTop();
  }

  /** The window's appearance changed: night follows it, or the hour, unless the owner flipped Night. */
  setTheme(dark: boolean, reduced: boolean) {
    this.nightByHand = false;
    this.dark = dark;
    this.setLook(dark || isNightHour(this.hour), reduced);
  }

  /** The app's minute tick: the hour (the sun moves, night falls at dusk) and the power state. */
  setClock(hour: number, power: Power) {
    this.hour = hour;
    this.power = power;
    this.stage?.setHour(hour);
    this.stage?.setPower(power);
    const night = this.dark || isNightHour(hour);
    if (!this.nightByHand && night !== this.night) this.setLook(night, this.calm);
    // the minute turned: the clock and the relative times in the overlay, never a frame
    else if (this.model) {
      this.renderTop();
      if (this.pick) this.renderCard();
    }
  }

  private setList(on: boolean) {
    this.list = on || !this.stage || !this.model;
    this.el.classList.toggle('listing', this.list);
    this.renderTools();
  }

  /** The bar names where the camera looks, as a path to click back along: Town › street › home. */
  private renderBar() {
    const v = this.stage?.where() ?? { kind: 'city' };
    const m = this.model!;
    const crumb = (label: string, go: () => void, here: boolean) =>
      h('button', { type: 'button', class: 'crumb', 'aria-current': here ? 'location' : 'false', onclick: go }, label);
    const path: Node[] = [crumb('Town', () => this.go(1), v.kind === 'city' || v.kind === 'place')];
    const r = v.kind === 'home' ? m.residents.get(v.id) : undefined;
    const d = m.districts.get(v.kind === 'district' ? v.id : r?.district ?? '');
    if (d) path.push(h('span', { class: 'sep' }, '›'), crumb(d.name, () => this.stage?.go({ kind: 'district', id: d.id }), v.kind === 'district'));
    if (r) path.push(h('span', { class: 'sep' }, '›'), crumb(`${r.name}’s ${r.kind === 'helper' ? 'stall' : 'home'}`, () => this.stage?.go({ kind: 'home', id: r.id }), true));
    const barKey = JSON.stringify([v, path.map((p) => p.textContent), !!this.stage]);
    if (barKey === this.barKey) return;
    this.barKey = barKey;
    this.parts.bar.replaceChildren(h('nav', { class: 'c', 'aria-label': 'Where you are' }, ...path), h('span', { class: 'tert hint' }, ...this.hint(v)));
  }

  /** The view bar's hint: only what works in this view, each word doing what it says. */
  private hint(v: View): (Node | string)[] {
    const k = (t: string) => h('kbd', {}, t);
    if (!this.stage) return ['Up and Down walk the list · Enter opens · ', k('⌘K'), ' find'];
    const talk = this.opts.dock ? 'Click anyone for their conversation' : 'Click anyone to talk';
    const carry = v.kind === 'district' || v.kind === 'home' ? [' · drag a home to move it'] : [];
    return [talk, ' · drag to move · scroll to zoom · ', k('⌥'), ' drag to turn', ...carry, ' · ', k('?'), ' keys'];
  }

  /** The three zoom levels; Street and Home follow what is selected, else the busiest street. */
  private go(level: 1 | 2 | 3) {
    const s = this.stage,
      m = this.model;
    if (!s || !m) return;
    const sel = this.pick?.kind === 'resident' ? m.residents.get(this.pick.id) : undefined;
    const busiest = [...m.districts.keys()].sort((a, b) => m.homesIn(b).length - m.homesIn(a).length || a.localeCompare(b))[0];
    const district = sel?.district ?? (this.pick?.kind === 'district' ? this.pick.id : busiest);
    const home = sel ?? m.homesIn(district)[0] ?? m.homesIn(busiest)[0];
    if (level === 1) s.go({ kind: 'city' });
    else if (level === 2 && district) s.go({ kind: 'district', id: district });
    else if (level === 3 && home) s.go({ kind: 'home', id: home.id });
    this.renderBar();
  }

  /** Selects something: its card opens, and the camera goes to it when `fly`. A resident the owner picks opens its
   *  conversation in the app's dock; one the app asks for (`from` the app) doesn't ask back. */
  select(t: Target, fly: boolean, from: 'owner' | 'app' = 'owner') {
    const same = this.pick?.kind === t.kind && this.pick.id === t.id;
    this.pick = t;
    if (t.kind === 'resident' && this.opts.dock && from === 'owner') {
      const r = this.model?.residents.get(t.id);
      if (r) this.opts.transport.open(sessionOf(r));
    }
    if (!same) this.openCard(t);
    else this.desk.plaque = undefined;
    const s = this.stage,
      m = this.model;
    if (s && m) {
      s.setInset(this.insetFor(t));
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

  /** The app's dock shows `session`'s conversation: its resident is picked and the camera goes to it. Asked before
   *  the town is read, it waits for the first snapshot. */
  focus(session: string) {
    const m = this.model;
    if (!m) {
      this.wantFocus = session;
      return;
    }
    this.wantFocus = null;
    const cur = this.pick?.kind === 'resident' ? m.residents.get(this.pick.id) : undefined;
    // the dock echoes what the owner picked: a helper's conversation is its lead's, so the helper stays picked
    if (cur && sessionOf(cur) === session) {
      this.stage?.go({ kind: 'home', id: cur.id });
      return;
    }
    const r = [...m.residents.values()].find((x) => x.kind === 'session' && sessionOf(x) === session);
    if (r) this.select({ kind: 'resident', id: r.id }, true, 'app');
  }

  private wantFocus: string | null = null;

  /** The device's time: the clock, ages and resident-minutes (tests fix it). */
  private now() {
    return this.opts.now?.() ?? new Date();
  }

  private renderCard() {
    const m = this.model;
    // the field the owner types in is kept across a redraw, with its caret
    const active = document.activeElement;
    const typing = active instanceof HTMLTextAreaElement && this.parts.panel.contains(active) ? active : null;
    const caret = typing ? [typing.selectionStart, typing.selectionEnd] : null;
    // beside the app's dock a resident's facts sit at the dock's head: one panel, and the town keeps its width
    const docked = !!this.opts.dock && this.pick?.kind === 'resident';
    this.tellPicked(docked && m && this.pick ? residentFacts(m, this.pick.id, this.now().getTime()) : null);
    const card = m && this.pick && !docked ? cardFor(m, this.pick, {
      pick: (t) => this.select(t, true),
      talk: (r) => void this.openLetter(r),
      draft: (text) => {
        if (this.desk.talk) this.desk.talk.draft = text;
      },
      send: (r) => void this.send(r),
      conversation: (r) => this.opts.transport.open(sessionOf(r)),
      plaque: (id) => void this.fetch(() => this.opts.transport.plaque(id), (p) => (this.desk.plaque = p)),
      revoke: (law) => void this.lawAct(() => this.opts.transport.revokeLaw(law), 'Law revoked. Its kind asks you again.'),
      remake: (kind) => void this.lawAct(() => this.opts.transport.makeLaw(kind), 'Law made again.'),
      inside: (r) => this.enter(r),
      unpin: (r) => void this.unpin(r),
      clear: (c) => void this.clear(c),
      answer: (id, answer) => void this.answer(id, answer),
      close: () => this.closeCard(),
      now: () => this.now().getTime(),
    }, { ...this.desk, docked: this.opts.dock }) : null;
    const fresh = card?.querySelector('textarea');
    if (typing && fresh) fresh.replaceWith(typing);
    this.parts.panel.replaceChildren(...(card ? [card] : []));
    this.parts.panel.classList.toggle('open', !!card);
    if (typing && caret && card?.contains(typing)) {
      typing.focus({ preventScroll: true });
      typing.setSelectionRange(caret[0], caret[1]);
    }
  }

  private lastPicked = 'null';

  /** Tells the app the picked resident's facts, only when they changed. */
  private tellPicked(facts: ResidentFacts | null) {
    const text = JSON.stringify(facts);
    if (text === this.lastPicked) return;
    this.lastPicked = text;
    this.opts.picked?.(facts);
  }

  /** The dock's head asks for something of the town: pick a helper or the lead, step inside, or let loom place a
   *  home again. */
  act(kind: 'pick' | 'inside' | 'unpin', resident: string) {
    const r = this.model?.residents.get(resident);
    if (!r) return;
    if (kind === 'pick') this.select({ kind: 'resident', id: r.id }, true);
    else if (kind === 'inside') this.enter(r);
    else void this.unpin(r);
  }

  /** What a card shows when it opens: the hall's laws and the yard are read from loom then, never kept up to date
   *  by the feed. */
  private openCard(t: Target) {
    this.desk = {};
    if (t.kind === 'place' && t.id === 'hall') void this.fetch(() => this.opts.transport.laws(), (l) => (this.desk.laws = l));
    if (t.kind === 'place' && t.id === 'yard') void this.fetch(() => this.opts.transport.yard(), (y) => (this.desk.yard = y));
    if (t.kind === 'place' && t.id === 'door') this.readNeeds();
  }

  /** The door's rows: Needs you as the app shows it, read again whenever loom's count moves. */
  private readNeeds() {
    this.needsAt = this.model?.summary.need_you ?? -1;
    void this.fetch(() => this.opts.transport.needsYou(), (n) => (this.desk.needs = n));
  }

  /** The owner answers a row at the door; loom records it as Needs you's own button does. */
  private async answer(id: string, answer: string) {
    if (this.desk.answering) return;
    this.desk.answering = id;
    this.renderCard();
    try {
      await this.opts.transport.answer(id, answer);
      this.toast(`Answered: ${answer}`);
      this.desk.answering = undefined;
      this.readNeeds();
    } catch (e) {
      this.desk.answering = undefined;
      this.desk.error = explainTown(e);
      this.renderCard();
    }
  }

  /** One read for the open card: its answer, or loom's words for why not, then the card drawn again. */
  private async fetch<T>(read: () => Promise<T>, keep: (v: T) => void) {
    const pick = this.pick;
    try {
      const v = await read();
      if (this.pick !== pick) return;
      keep(v);
      this.desk.error = undefined;
    } catch (e) {
      if (this.pick !== pick) return;
      this.desk.error = explainTown(e);
    }
    this.renderCard();
  }

  /** The letter box opens with how a letter to `r` would travel and what it costs. */
  private async openLetter(r: ResidentView) {
    this.desk.talk = { to: r.id, draft: '' };
    this.renderCard();
    this.parts.panel.querySelector('textarea')?.focus();
    try {
      const plan = await this.opts.transport.route(r.id);
      if (this.desk.talk?.to === r.id) this.desk.talk.plan = plan;
    } catch (e) {
      this.desk.error = explainTown(e);
    }
    this.renderCard();
  }

  /** Sends the owner's letter, then reads its receipts: where it went and how it travels. */
  private async send(r: ResidentView) {
    const talk = this.desk.talk;
    const text = talk?.draft.trim();
    if (!talk || !text || talk.busy) return;
    talk.busy = true;
    (document.activeElement as HTMLElement | null)?.blur();
    this.renderCard();
    try {
      const said = await this.opts.transport.say(r.id, text);
      talk.sent = said.sent.id;
      talk.plan = said.plan;
      talk.draft = '';
      talk.receipts = await this.opts.transport.receipts(said.sent.id);
      this.desk.error = undefined;
      this.toast(`Sent to ${r.name}: ${said.plan.note}`);
    } catch (e) {
      this.desk.error = explainTown(e);
    } finally {
      talk.busy = false;
    }
    this.renderCard();
  }

  /** Revokes or makes a law, then reads the hall's laws again. */
  private async lawAct(act: () => Promise<unknown>, done: string) {
    try {
      await act();
      this.toast(done);
      await this.fetch(() => this.opts.transport.laws(), (l) => (this.desk.laws = l));
    } catch (e) {
      this.desk.error = explainTown(e);
      this.renderCard();
    }
  }

  /** A roadblock's clear: a letter and a law are the town's own calls; anything else the app carries out. */
  private async clear(c: Clear) {
    if (this.opts.clear) return this.opts.clear(c);
    try {
      const args = c.args as Record<string, unknown>;
      if (c.op === 'town.say') {
        const said = await this.opts.transport.say(String(args.to), String(args.text));
        this.toast(`Asked: ${said.plan.note}`);
      } else if (c.op === 'town.law.make') {
        const from = Array.isArray(args.from) ? args.from.map(String) : undefined;
        const law = await this.opts.transport.makeLaw(String(args.kind), from);
        this.toast(`Law ${law.id}: ${law.label}`);
      } else await this.opts.transport.clear(c);
    } catch (e) {
      this.desk.error = explainTown(e);
      this.renderCard();
    }
  }

  /** Where the card for `t` covers the town: the right, or the left beside the app's dock. */
  private insetFor(t: Target | null): number {
    if (!t) return 0;
    return this.opts.dock && t.kind === 'resident' ? 0 : CARD_COVERS;
  }

  private closeCard() {
    this.pick = null;
    this.desk = {};
    this.stage?.setInset(0);
    if (this.stage) {
      this.stage.selected = null;
      if (this.model) this.stage.setModel(this.model);
    }
    this.renderCard();
  }

  /** Steps into a home: the office of its session, over the town, until Esc or Back. */
  private enter(r: ResidentView) {
    if (!this.opts.inside) return;
    this.insideOf = r;
    const host = this.parts.inside;
    host.hidden = false;
    const back = h('button', { type: 'button', class: 'glass btn back', onclick: () => this.leave() }, '‹ Town');
    host.replaceChildren(back);
    this.pause();
    this.leaveInside = this.opts.inside(r, host);
    back.focus();
  }

  private leave() {
    this.closeInside();
    this.run();
    this.stage?.invalidate();
  }

  private closeInside() {
    this.leaveInside?.();
    this.leaveInside = null;
    this.insideOf = null;
    this.parts.inside.hidden = true;
    this.parts.inside.replaceChildren();
  }

  private carry(on: boolean) {
    clearTimeout(this.carryTimer);
    if (on) {
      void this.opts.transport.hold(CARRY_MAX_MS / 1000).catch(() => {});
      // a drag left open (a lost pointer) ends by itself; loom's hold ends at the same time
      this.carryTimer = window.setTimeout(() => this.stage?.cancelCarry(), CARRY_MAX_MS);
      this.toast('Drop the home on a lot of its street. Esc cancels.');
    } else void this.opts.transport.hold(0).catch(() => {});
  }

  /** A home dropped on another lot of its street: it takes that home's place in loom, which swaps the two. */
  private async drop(resident: string, district: string, x: number, z: number) {
    const m = this.model;
    const r = m?.residents.get(resident);
    const d = m?.districts.get(district);
    if (!m || !d) return;
    const slot = nearestLot(lotsOf(d), x, z);
    const other = m.homesIn(district)[slot];
    const to = m.coreLotAt(district, slot);
    if (!to || other?.id === resident) return;
    try {
      await this.opts.transport.pin(resident, district, to.x, to.z);
      this.say(`${r?.name ?? 'The home'} moved. Loom keeps it there.`);
      this.toast(`${r?.name ?? 'The home'} moved. Loom keeps it there until you let it place it.`);
    } catch (e) {
      this.toast(explainTown(e));
    } finally {
      void this.opts.transport.hold(0).catch(() => {});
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
    // talk shows over the speaker's head when its name is on screen, else as a toast
    if (c.k === 'talk') {
      // the speaker walks over to the one it talks to; its words show over its head once it is there
      const there = this.stage?.visit(c.from, c.to);
      // the words wait for the walk to end, however slowly frames come; past a while they go to a toast
      const speak = (tries = 0) => {
        if (this.stage?.say(c.from, c.text)) return;
        if (tries < SPEAK_TRIES && this.stage?.isWalking(c.from)) window.setTimeout(() => speak(tries + 1), SPEAK_RETRY_MS);
        else this.toast(`${name(c.from)} → ${name(c.to)}: ${c.text}`);
      };
      if (there) window.setTimeout(() => speak(), there * 1000);
      else speak();
      this.say(`${name(c.from)} to ${name(c.to)}: ${c.text}`);
    } else if (c.k === 'ring') {
      this.stage?.say(c.from, c.text);
      this.toast(`${name(c.from)} rings your door: ${c.text}`);
    }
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

  /** After repeated crashes: the list, and one button to try the 3D town again. */
  private showStopped(reopen: () => void) {
    const note = h('div', { class: 'glass stopped', role: 'status' }, h('span', {}, 'The town stopped. '), h('button', { type: 'button', class: 'btn', onclick: reopen }, 'Reopen'));
    this.el.append(note);
  }

  private fail(e: unknown) {
    // a loom from before the town shows the list with the news, never an error
    if (beforeTown(e)) {
      this.setList(true);
      this.tree.notice(NEEDS_TOWN);
      return;
    }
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
    // who and where first: the homes (those with questions for you first), the places, the streets, the helpers;
    // the town's own settings last, under Settings
    const sessions = [...m.residents.values()].filter((r) => r.kind === 'session').sort((a, b) => (b.needs_you ?? 0) - (a.needs_you ?? 0) || a.name.localeCompare(b.name));
    const helpers = [...m.residents.values()].filter((r) => r.kind === 'helper').sort((a, b) => a.name.localeCompare(b.name));
    const who = (r: ResidentView) => ({
      label: r.name,
      sub: r.kind === 'helper' ? `${r.role ?? 'helper'} of ${m.residents.get(r.parent ?? '')?.name ?? ''}` : `${m.districts.get(r.district)?.name ?? ''}${r.needs_you ? ` · ${r.needs_you} for you` : ''}`,
      t: { kind: 'resident', id: r.id } as Target,
    });
    const all: ({ label: string; sub: string; t: Target } | { label: string; sub: string; run: () => void })[] = [
      ...sessions.map(who),
      ...(['door', 'hall', 'everyone', 'ideas', 'yard', 'memory'] as const).map((id) => ({ label: { door: 'Your door', hall: 'Town hall', everyone: 'Everyone', ideas: 'Idea board', yard: 'Workshop yard', memory: 'Memory lane' }[id], sub: 'place', t: { kind: 'place', id } as Target })),
      ...[...m.districts.values()].sort((a, b) => m.homesIn(b.id).length - m.homesIn(a.id).length || a.name.localeCompare(b.name)).map((d) => ({ label: d.name, sub: 'street', t: { kind: 'district', id: d.id } as Target })),
      ...helpers.map(who),
      ...(this.stage ? [{ label: 'Look: Blocks / Smooth', sub: `Settings · now ${blocks ? 'Blocks' : 'Smooth'}`, run: () => this.useLook(blocks ? 'smooth' : 'blocks') }, ...this.graphicsRows().map((r) => ({ ...r, sub: `Settings · ${r.sub}` }))] : []),
    ];
    const ROWS = 10;
    let shown = all.slice(0, ROWS);
    let at = 0;
    const draw = () => {
      const q = input.value.trim().toLowerCase();
      // a name that starts with what was typed first, then one that has it, then a row whose detail has it
      const rank = (x: (typeof all)[number]) => {
        const label = x.label.toLowerCase();
        return label.startsWith(q) ? 0 : label.includes(q) ? 1 : x.sub.toLowerCase().includes(q) ? 2 : 3;
      };
      shown = (q ? all.map((x, i) => ({ x, i, r: rank(x) })).filter((y) => y.r < 3).sort((a, b) => a.r - b.r || a.i - b.i).map((y) => y.x) : all).slice(0, ROWS);
      at = Math.min(at, Math.max(0, shown.length - 1));
      out.replaceChildren(
        ...shown.map((x, i) =>
          h('li', { role: 'option', id: `cmd-${i}`, 'aria-selected': i === at ? 'true' : 'false', onclick: () => pick(x), onpointermove: () => mark(i) }, h('b', {}, x.label), ' ', h('span', { class: 'tert' }, x.sub)),
        ),
        ...(shown.length ? [] : [h('li', { class: 'none' }, 'Nothing matches')]),
      );
      input.setAttribute('aria-activedescendant', shown.length ? `cmd-${at}` : '');
    };
    const mark = (i: number) => {
      if (i === at) return;
      at = i;
      out.querySelectorAll('[role=option]').forEach((li, k) => li.setAttribute('aria-selected', k === at ? 'true' : 'false'));
      out.children[at]?.scrollIntoView({ block: 'nearest' });
      input.setAttribute('aria-activedescendant', `cmd-${at}`);
    };
    const pick = (x: (typeof all)[number]) => {
      this.closeCommand();
      if ('run' in x) x.run();
      else this.select(x.t, true);
    };
    input.addEventListener('input', () => {
      at = 0;
      draw();
    });
    input.addEventListener('keydown', (e) => {
      if (e.key === 'ArrowDown' || (e.key === 'n' && e.ctrlKey)) mark((at + 1) % Math.max(1, shown.length));
      else if (e.key === 'ArrowUp' || (e.key === 'p' && e.ctrlKey)) mark((at - 1 + shown.length) % Math.max(1, shown.length));
      else if (e.key === 'Enter') {
        if (shown[at]) pick(shown[at]);
      } else if (e.key === 'Tab') {
        // Tab completes the field to the marked row; Shift-Tab steps back
        if (e.shiftKey) mark((at - 1 + shown.length) % Math.max(1, shown.length));
        else if (shown[at] && input.value !== shown[at].label) {
          const chosen = shown[at];
          input.value = chosen.label;
          draw();
          // the completed row stays the marked one, wherever the new list puts it
          mark(Math.max(0, shown.indexOf(chosen)));
        } else mark((at + 1) % Math.max(1, shown.length));
      } else if (e.key === 'Escape' || (e.key === 'k' && (e.metaKey || e.ctrlKey))) this.closeCommand();
      else return;
      e.preventDefault();
      e.stopPropagation();
    });
    input.setAttribute('role', 'combobox');
    input.setAttribute('aria-expanded', 'true');
    input.setAttribute('aria-controls', 'cmd-list');
    out.id = 'cmd-list';
    c.replaceChildren(h('div', { class: 'glass palette' }, input, out));
    // a click beside the box closes it, as Esc does
    c.onpointerdown = (e) => {
      if (e.target === c) this.closeCommand();
    };
    c.hidden = false;
    draw();
    input.focus();
  }

  /** `?`: every key and gesture the town answers, in one card. */
  private showKeys() {
    const c = this.parts.command;
    const row = (keys: string[], what: string) => h('li', {}, h('span', { class: 'keys' }, ...keys.map((x) => h('kbd', {}, x))), ' ', what);
    c.replaceChildren(
      h('div', { class: 'glass palette keys-help', role: 'dialog', 'aria-label': 'Keys' },
        h('b', {}, 'Moving around'),
        h('ul', {},
          row(['drag'], 'move over the town'),
          row(['⌥ drag', 'right drag'], 'turn'),
          row(['scroll'], 'zoom to the pointer'),
          row(['pinch'], 'zoom'),
          row(['double-click'], 'fly there'),
          row(['W', 'A', 'S', 'D'], 'or the arrows: move'),
          row(['Q', 'E'], 'turn'),
          row(['−', '='], 'zoom'),
          row(['1', '2', '3'], 'City, Street, Home'),
        ),
        h('b', {}, 'Doing things'),
        h('ul', {},
          row(['click'], this.opts.dock ? 'a resident: their conversation and what they do, beside the town' : 'anyone: their card'),
          row(['drag a home'], 'move it to another lot of its street'),
          row(['⌘K', '/'], 'find a resident, street or place; settings'),
          row(['↑', '↓'], 'in a card or list: step through it'),
          row(['Esc'], 'close the top card, cancel a drag, leave a home'),
        ),
      ),
    );
    c.onpointerdown = (e) => {
      if (e.target === c) this.closeCommand();
    };
    c.hidden = false;
  }

  /** ⌘K → Graphics: the quality tier (with the town's own pick for this Mac) and ambient motion. */
  private graphicsRows(): { label: string; sub: string; run: () => void }[] {
    const s = this.stage!;
    const TIER: Record<TierName, [string, string]> = { high: ['High', 'sharper shadows, night bloom'], balanced: ['Balanced', 'soft shadows, glowing lamps'], low: ['Low', 'no shadow map or bloom, 1x pixels; lightest'] };
    const picked = s.tierPicked;
    const rows = (Object.keys(TIER) as TierName[]).map((k) => ({
      label: `Graphics: ${TIER[k][0]}`,
      sub: `${TIER[k][1]}${picked === k ? ' · picked for this Mac' : ''}${s.tier === k ? ' · on' : ''}`,
      run: () => this.useTier(k),
    }));
    if (s.tier !== 'auto') rows.push({ label: 'Graphics: Auto', sub: `let the town pick${picked ? ` (${TIER[picked][0]})` : ''}`, run: () => this.useTier('auto') });
    const AMB: Record<Ambient, string> = { attended: "while you're here (settles after 20 s)", always: 'always, at 30 fps', off: 'off: draws only when something changes' };
    rows.push({ label: 'Ambient motion', sub: `now ${AMB[s.ambient]}`, run: () => this.useAmbient(nextAmbient(s.ambient)) });
    return rows;
  }

  private save(p: Partial<Prefs>) {
    this.prefs = { ...this.prefs, ...p };
    this.opts.savePrefs?.(this.prefs);
  }

  /** Switches the town's look and remembers it for next time. */
  useLook(name: LookName) {
    this.stage?.useLook(name);
    this.el.classList.remove('look-blocks', 'look-smooth');
    this.el.classList.add(`look-${name}`);
    this.save({ look: name });
    this.toast(name === 'blocks' ? 'Look: Blocks' : 'Look: Smooth');
  }

  useTier(t: TierChoice) {
    this.stage?.setTier(t);
    this.renderTools();
    this.save({ tier: t });
    this.toast(t === 'auto' ? 'Graphics: Auto' : `Graphics: ${t[0].toUpperCase()}${t.slice(1)}`);
  }

  useAmbient(a: Ambient) {
    this.stage?.setAmbient(a);
    this.save({ ambient: a });
    this.toast(a === 'attended' ? "Ambient motion while you're here" : a === 'always' ? 'Ambient motion always' : 'Ambient motion off');
  }

  private closeCommand() {
    this.parts.command.hidden = true;
    this.parts.command.replaceChildren();
  }

  private readonly onKey = (e: KeyboardEvent) => {
    const typing = e.target instanceof HTMLInputElement || e.target instanceof HTMLTextAreaElement;
    // Esc is always the town's: it closes the top thing open and never reaches the app
    if (e.key === 'Escape') {
      e.preventDefault();
      this.escape(e.target);
      return;
    }
    // with ⌘ down macOS sends no key-up for the other keys, so a held camera key would run on forever
    if (e.metaKey || e.key === 'Meta') this.stage?.releaseKeys();
    if (typing || this.tree.movingNow || this.leaveInside) return;
    if (e.key === '/' || (e.key === 'k' && (e.metaKey || e.ctrlKey))) {
      e.preventDefault();
      return this.parts.command.hidden ? this.openCommand() : this.closeCommand();
    }
    if (e.key === '?') {
      e.preventDefault();
      return this.parts.command.hidden ? this.showKeys() : this.closeCommand();
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    // arrows walk the open card's buttons, and the list's rows, before they move the camera
    if (this.tree.el.contains(e.target as Node)) return;
    if (this.parts.panel.contains(e.target as Node) && rove(this.parts.panel, e)) return;
    const cam = CAMERA_KEYS[e.code];
    if (cam && this.stage) {
      e.preventDefault();
      this.stage.hold(cam, true);
      return;
    }
    if (e.key === '1' || e.key === '2' || e.key === '3') this.go(Number(e.key) as 1 | 2 | 3);
  };

  private readonly onKeyUp = (e: KeyboardEvent) => {
    const cam = CAMERA_KEYS[e.code];
    if (cam) this.stage?.hold(cam, false);
  };

  /** Esc closes the topmost thing: a drag, the inside of a home, the find box, then the card. */
  private escape(target: EventTarget | null) {
    if (this.stage?.carrying) return this.stage.cancelCarry();
    if (this.tree.movingNow) return;
    if (this.leaveInside) return this.leave();
    if (!this.parts.command.hidden) return this.closeCommand();
    if (target instanceof HTMLElement && this.parts.panel.contains(target)) target.blur();
    if (this.pick) return this.closeCard();
    // nothing of the town's was open: the app's own panel is next, never the window
    this.opts.escape?.();
  }

  private readonly onResize = () => this.stage?.resize();
  private readonly onVisibility = () => this.setHidden(document.visibilityState === 'hidden');

  /** The app hides the page (another page shows, the window minimises): no reads, no frames. */
  setHidden(hidden: boolean) {
    this.hidden = hidden;
    clearTimeout(this.releaseTimer);
    if (hidden) {
      this.pause();
      this.stage?.cancelCarry();
      if (this.stage) this.releaseTimer = window.setTimeout(() => this.release(), this.opts.releaseAfterMs ?? RELEASE_AFTER_MS);
    } else {
      if (this.released) this.rebuild();
      this.run();
    }
  }

  dispose() {
    this.pause();
    this.unsubscribe?.();
    clearTimeout(this.carryTimer);
    clearTimeout(this.toastTimer);
    clearTimeout(this.releaseTimer);
    this.leaveInside?.();
    document.removeEventListener('keydown', this.onKey);
    document.removeEventListener('keyup', this.onKeyUp);
    window.removeEventListener('resize', this.onResize);
    document.removeEventListener('visibilitychange', this.onVisibility);
    this.stage?.dispose();
    this.el.remove();
  }
}

export { sessionOf } from './card';
