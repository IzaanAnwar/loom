// The room as a list, with the same data as the map: one row per roommate. A row's arrow keys pick another desk
// for it and Enter pins it there, the keyboard's drag. It needs no WebGL.
import { h, cls } from './dom';
import { dropHint, stepPod, type Arrow } from './drag';
import { floorOf, lotAt, podsOf, type Floor } from './layout';
import { needsYouTotal, type Mate, type Room } from './roster';

export interface ListActions {
  select(handle: string): void;
  move(handle: string, lot: number): void;
  unpin(handle: string): void;
}

export class OfficeList {
  readonly el = h('section', { class: 'list', 'aria-label': 'Roommates' });
  /** The desk a row's arrows picked, before Enter pins it. */
  private target: { who: string; lot: number } | null = null;
  private room: Room | null = null;
  private selected: string | null = null;

  constructor(private readonly act: ListActions) {}

  show(room: Room, selected: string | null) {
    this.room = room;
    this.selected = selected;
    this.draw();
  }

  private draw() {
    const room = this.room;
    if (!room) return;
    const focused = (document.activeElement as HTMLElement | null)?.dataset?.handle;
    const floor = floorOf(room.spots, [...room.mates.map((m) => m.desk), ...room.held.map((d) => d.desk)]);
    const where = place(floor);
    const lotOf = (m: Mate) => lotAt(floor, m.desk);
    const t = this.target;
    const helpers = room.mates.reduce((n, m) => n + m.helpers.length, 0);
    this.el.replaceChildren(
      h('p', { class: 'sum' }, `${room.mates.length} roommates · ${helpers} helpers${room.away ? ` · ${room.away} away` : ''} · ${needsYouTotal(room)} need you`),
      h('p', { class: 'help', id: 'office-list-help' }, 'Select a roommate, then use the arrow keys to pick another desk and Enter to move it there.'),
      h(
        'table',
        {},
        h('thead', {}, h('tr', {}, ['Roommate', 'Status', 'Doing', 'Helpers', 'Needs you', 'Desk', 'Hears first'].map((c) => h('th', { scope: 'col' }, c)))),
        h(
          'tbody',
          {},
          room.mates.map((m) =>
            h(
              'tr',
              { class: cls('', { on: this.selected === m.handle }) || null },
              h(
                'th',
                { scope: 'row' },
                h(
                  'button',
                  {
                    'data-handle': m.handle,
                    'aria-describedby': 'office-list-help',
                    'aria-pressed': String(this.selected === m.handle),
                    onclick: () => this.act.select(m.handle),
                    onkeydown: (e: Event) => this.key(e as KeyboardEvent, m.handle, floor),
                  },
                  h('span', { class: 'swatch', style: `background:${m.hue}` }),
                  m.handle,
                ),
              ),
              h('td', {}, m.status),
              h('td', {}, m.action ?? ''),
              h('td', {}, m.helpers.map((x) => x.name).join(', ') || '—'),
              h('td', { class: m.needsYou > 0 ? 'ask' : null }, m.needsYou || '—'),
              h(
                'td',
                {},
                `${where(lotOf(m))}${m.desk.pinned ? ' · pinned' : ''}`,
                t?.who === m.handle && t.lot !== lotOf(m) && h('span', { class: 'to' }, ` → ${where(t.lot)}`),
                m.desk.pinned && h('button', { class: 'link', onclick: () => this.act.unpin(m.handle) }, 'Let loom place it'),
              ),
              h('td', {}, m.near.slice(0, 3).join(', ') || '—'),
            ),
          ),
        ),
      ),
      h('p', { class: 'live', 'aria-live': 'polite' }, t ? dropHint(room, floor, t.who, t.lot) : ''),
    );
    // redrawing replaces the rows: the keyboard stays on the roommate it was on
    if (focused) this.el.querySelector<HTMLElement>(`button[data-handle="${CSS.escape(focused)}"]`)?.focus();
  }

  private key(e: KeyboardEvent, who: string, floor: Floor) {
    const room = this.room!;
    const pods = podsOf(floor, [...room.mates.map((m) => lotAt(floor, m.desk)), ...room.held.map((d) => lotAt(floor, d.desk))]);
    const from = this.target?.who === who ? this.target.lot : lotAt(floor, room.mates.find((m) => m.handle === who)!.desk);
    if (e.key.startsWith('Arrow')) {
      e.preventDefault();
      this.target = { who, lot: stepPod(floor, pods, from, e.key as Arrow) };
    } else if (e.key === 'Enter' && this.target?.who === who) {
      e.preventDefault();
      const lot = this.target.lot;
      this.target = null;
      this.act.move(who, lot);
    } else if (e.key === 'Escape') this.target = null;
    else return;
    this.draw();
  }
}

/** A lot as the list says it: its column and row on the floor. */
function place(floor: Floor) {
  const cols = [...new Set(floor.lots.map((l) => Math.round(l.x * 10)))].sort((a, b) => a - b);
  const rows = [...new Set(floor.lots.map((l) => Math.round(l.z * 10)))].sort((a, b) => a - b);
  return (lot: number) => {
    const l = floor.lots[lot];
    return l ? `column ${cols.indexOf(Math.round(l.x * 10)) + 1}, row ${rows.indexOf(Math.round(l.z * 10)) + 1}` : 'off the grid';
  };
}
