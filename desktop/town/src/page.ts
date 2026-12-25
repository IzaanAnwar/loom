// The page around the 3D office: the toolbar, the side panel, the message ticker, hints and toasts, and a list
// view of the same room. Without WebGL the list still shows the room, read straight from the transport.
import { h, cls } from './dom';
import { dropOn } from './drag';
import { floorOf } from './layout';
import { OfficeList } from './list';
import type { LentGl } from './gl';
import type { Office, OfficeView, Player } from './office';
import { followVisibility, ReadPacer } from './pacer';
import { matePanel } from './panel';
import { fromSnapshot, mateOf, needsYouTotal, type Mate, type Room, type TickerLine } from './roster';
import { explain, type RoomTransport } from './transport';

export interface PageOptions {
  transport: RoomTransport;
  night: boolean;
  reduced: boolean;
  player?: Player;
  /** The sun's hour in the light look; the local time by default. */
  hour?: number;
  frozenAt?: number;
  /** Keep frames readable for screenshots. */
  capture?: boolean;
  /** Draw with this renderer (the town's, while it is inside a home) instead of making one. */
  gl?: LentGl;
  onopen?: (mate: Mate) => void;
}


export class OfficePage {
  readonly el: HTMLDivElement;
  private office: Office | null = null;
  /** The 3D office once it runs; null without WebGL. */
  get scene3d(): Office | null {
    return this.office;
  }
  private view: OfficeView | null = null;
  private failed: string | null = null;
  private list = false;
  private panelFor: string | null = null;
  private dark: boolean;
  private calm: boolean;
  private stop: () => void = () => {};
  /** The list-only reader's pacer, for tests. */
  listPacer: ReadPacer | null = null;
  private gone = false;
  private shown = { ticker: '', panel: '' };
  private readonly listView: OfficeList;
  private readonly parts = {
    title: h('div', { class: 'glass title' }),
    fit: h('button', { title: 'Frame everyone (0)', onclick: () => this.office?.fit() }, 'Fit'),
    night: h('button', { title: 'Night lamps on or off', onclick: () => this.setLook(!this.dark, this.calm) }),
    calm: h('button', { title: 'No walking or bouncing: people fade to their new place', onclick: () => this.setLook(this.dark, !this.calm) }, 'Calm'),
    list: h('button', { title: 'The room as a list', onclick: () => this.toggleList() }, 'List'),
    panel: h('div', { class: 'panel-slot' }),
    ticker: h('div', { class: 'ticker-slot' }),
    hint: h('div', { class: 'glass hint', 'aria-live': 'polite' }),
    notice: h('div', { class: 'notice-slot' }),
    error: h('div', { class: 'error-slot' }),
    hud: h('div', { class: 'hud-slot' }),
  };

  constructor(
    target: HTMLElement,
    private readonly opts: PageOptions,
  ) {
    this.dark = opts.night;
    this.calm = opts.reduced;
    this.listView = new OfficeList({
      select: (who) => this.select(who),
      move: (who, lot) => this.move(who, lot),
      unpin: (who) => void this.unpin(who),
    });
    const p = this.parts;
    this.el = h(
      'div',
      { class: 'office', tabindex: 0, role: 'application', 'aria-label': 'The room as an office' },
      h('div', { class: 'top' }, p.title, h('div', { class: 'glass tools', role: 'toolbar', 'aria-label': 'Office' }, p.fit, p.night, p.calm, p.list, !opts.player && h('span', { class: 'live', title: 'Reads the room as it changes' }, h('i'), 'Live'))),
      this.listView.el,
      p.panel,
      p.ticker,
      p.hint,
      p.notice,
      p.error,
      p.hud,
      h('p', { class: 'help' }, 'Drag a roommate to another desk · Click for details · Double-click to zoom · Esc to put back'),
    );
    target.appendChild(this.el);
    this.draw();
    void this.boot();
  }

  private async boot() {
    try {
      const [{ Office }, { bindInput }] = await Promise.all([import('./office'), import('./input')]);
      if (this.gone) return;
      const o = new Office(this.el, {
        transport: this.opts.transport,
        night: this.dark,
        reduced: this.calm,
        player: this.opts.player,
        hour: this.opts.hour,
        frozenAt: this.opts.frozenAt,
        capture: this.opts.capture,
        gl: this.opts.gl,
        onView: (v) => {
          this.view = v;
          this.draw();
        },
      });
      const unbind = bindInput(o, (who) => {
        this.panelFor = who;
        this.draw();
      });
      this.office = o;
      this.stop = () => {
        unbind();
        o.destroy();
      };
      await o.start();
    } catch (e) {
      // no WebGL (an old GPU, a locked-down view): the list shows the room
      this.stop();
      this.office = null;
      this.failed = e instanceof Error ? e.message : String(e);
      this.list = true;
      this.readForList();
      this.el.dataset.ready = 'true';
    }
  }

  /** Without the 3D office, the list reads loom's snapshot itself. */
  private readForList() {
    const t = this.opts.transport;
    const read = () =>
      t
        .snapshot()
        .then((snap) => {
          const room = fromSnapshot(snap, Date.now(), this.view?.room ?? undefined);
          this.view = { room, selected: this.view?.selected ?? null, hint: null, notice: this.view?.notice ?? null, error: null, stats: null };
          this.draw();
        })
        .catch((e) => {
          this.view = { ...(this.view ?? { room: null, selected: null, hint: null, notice: null, stats: null }), error: explain(e) };
          this.draw();
        });
    // read like the 3D office: on the app's wakes, one at a time, and a safety read while shown
    const pacer = new ReadPacer(read);
    const unsubscribe = t.subscribe(() => pacer.wake());
    pacer.start();
    const unwatch = followVisibility(pacer);
    this.listPacer = pacer;
    this.stop = () => {
      unsubscribe();
      unwatch();
      pacer.stop();
    };
    pacer.wake();
  }

  setLook(night: boolean, reduced: boolean) {
    this.dark = night;
    this.calm = reduced;
    this.office?.setTheme(night);
    this.office?.setReduced(reduced);
    this.draw();
  }

  private toggleList() {
    this.list = !this.list;
    this.draw();
  }

  private select(who: string) {
    this.office?.select(who);
    this.panelFor = who;
    if (!this.office && this.view) this.view = { ...this.view, selected: who };
    this.draw();
  }

  private closePanel() {
    this.office?.select(null);
    this.panelFor = null;
    this.draw();
  }

  private move(who: string, lot: number) {
    if (this.office) return this.office.pinTo(who, lot);
    const room = this.view?.room;
    if (!room) return;
    const plan = dropOn(room, floorOf(room.spots, [...room.mates.map((m) => m.desk), ...room.held.map((d) => d.desk)]), who, lot);
    if (plan) void this.opts.transport.pin(who, plan.to.x, plan.to.z).finally(() => this.opts.transport.snapshot().then((s) => this.show(fromSnapshot(s, Date.now(), room))));
  }

  private async unpin(who: string) {
    if (this.office) return this.office.letLoomPlace(who);
    await this.opts.transport.unpin(who).catch(() => {});
  }

  private show(room: Room) {
    if (this.view) this.view = { ...this.view, room };
    this.draw();
  }

  /** Brings every part up to date with the view; a part is rebuilt only when what it shows changed. */
  private draw() {
    const p = this.parts;
    const v = this.view;
    const room = v?.room ?? null;
    this.el.className = cls('office', { night: this.dark, still: this.calm });
    p.night.textContent = this.dark ? 'Day' : 'Night';
    p.night.setAttribute('aria-pressed', String(this.dark));
    p.calm.setAttribute('aria-pressed', String(this.calm));
    p.list.setAttribute('aria-pressed', String(this.list));
    p.list.disabled = !!this.failed;
    p.fit.disabled = this.list;
    p.title.replaceChildren(h('b', {}, 'Room'), ...this.counts(room));

    this.listView.el.hidden = !(this.list && room);
    if (this.list && room) this.listView.show(room, v?.selected ?? null);

    const mate = room && this.panelFor && !this.list ? mateOf(room, this.panelFor) : undefined;
    const hears = mate ? (this.office?.hearing(mate.handle) ?? []) : [];
    const panelKey = mate ? JSON.stringify([mate, hears, room!.ticker]) : '';
    if (panelKey !== this.shown.panel) {
      this.shown.panel = panelKey;
      p.panel.replaceChildren(mate ? matePanel(room!, mate, hears, { close: () => this.closePanel(), unpin: (w) => void this.unpin(w), open: this.opts.onopen }) : '');
    }

    const ticker = room && !this.list ? room.ticker.slice(0, 3) : [];
    const tickerKey = JSON.stringify(ticker);
    if (tickerKey !== this.shown.ticker) {
      this.shown.ticker = tickerKey;
      p.ticker.replaceChildren(ticker.length ? h('ol', { class: 'glass ticker', 'aria-label': 'Just said' }, ticker.map((t) => this.line(room!, t))) : '');
    }

    p.hint.className = cls('glass hint', { on: !!v?.hint });
    p.hint.textContent = v?.hint ?? '';
    p.notice.replaceChildren(v?.notice ? h('div', { class: 'glass toast', role: 'status' }, v.notice, h('button', { 'aria-label': 'Dismiss', onclick: () => this.office?.dismissNotice() }, 'OK')) : '');
    const error = this.failed ? `The 3D office can't run here (${this.failed}); the list shows the room.` : v?.error;
    p.error.replaceChildren(error ? h('div', { class: 'glass toast error', role: 'alert' }, error) : '');
    p.hud.replaceChildren(v?.stats ? h('div', { class: 'glass hud' }, `${v.stats.fps} fps · worst frame ${v.stats.worst} ms · ${v.stats.calls} draws · ${v.stats.characters} people`) : '');
  }

  private counts(room: Room | null): Node[] {
    if (!room) return [];
    const helpers = room.mates.reduce((n, m) => n + m.helpers.length, 0);
    const busy = room.mates.filter((m) => m.status === 'busy').length;
    const needs = needsYouTotal(room);
    const parts: Node[] = [h('span', {}, `${room.mates.length} roommates · ${helpers} helpers · ${busy} busy`)];
    if (needs > 0) parts.push(h('span', { class: 'need' }, `${needs} need you`));
    return parts;
  }

  /** A ticker line; it opens its sender's conversation (a helper's session, else the one it was sent to). */
  private line(room: Room, t: TickerLine) {
    const thread = mateOf(room, t.from) ?? room.mates.find((m) => m.helpers.some((x) => x.handle === t.from)) ?? (t.to ? mateOf(room, t.to) : undefined);
    const body = [h('b', {}, t.from), h('span', {}, `→ ${t.to ?? 'everyone'}`), t.text];
    const open = this.opts.onopen;
    return h(
      'li',
      { class: t.toOwner ? 'ask' : null },
      thread && open ? h('button', { type: 'button', title: `Open the conversation with ${thread.handle}`, onclick: () => open(thread) }, body) : h('p', {}, body),
    );
  }

  destroy() {
    this.gone = true;
    this.stop();
    this.el.remove();
  }
}
