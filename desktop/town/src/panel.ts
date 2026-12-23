// The side panel for the selected roommate: status and action in plain words, questions waiting on the owner,
// helpers by kind and item, who it hears first, and the desk's pin.
import { h } from './dom';
import type { Mate, Room } from './roster';

export interface PanelActions {
  close(): void;
  unpin(handle: string): void;
  open?(mate: Mate): void;
}

const status = (s: string) => (s === 'busy' ? 'Busy' : s === 'idle' ? 'Idle' : s === 'quiet' ? 'Quiet' : 'Here');
const vendor = (runtime?: string) => (runtime === 'codex' ? 'Codex' : runtime === 'claude' ? 'Claude Code' : '');

export function matePanel(room: Room, mate: Mate, hears: string[], act: PanelActions): HTMLElement {
  const since = mate.since ? new Date(mate.since).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : '';
  const recent = room.ticker.filter((t) => t.from.split('/')[0] === mate.handle || t.to === mate.handle);
  const muted = (text: string) => h('p', { class: 'muted' }, text);
  return h(
    'aside',
    { class: 'panel', 'aria-label': `${mate.handle}'s desk` },
    h('button', { class: 'close', 'aria-label': 'Close the panel', onclick: () => act.close() }, 'Close'),
    h('header', {}, h('span', { class: 'swatch', style: `background:${mate.hue}` }), h('h2', {}, mate.handle), vendor(mate.runtime) && h('span', { class: 'muted' }, vendor(mate.runtime))),
    h('p', { class: 'row' }, h('b', {}, status(mate.status)), since ? ` since ${since}` : '', mate.action ? ` · ${mate.action}` : ''),
    mate.needsYou > 0 && h('p', { class: 'row ask' }, `${mate.needsYou} question${mate.needsYou === 1 ? '' : 's'} wait on you`),
    mate.work.length > 0 && [h('h3', {}, 'Items'), h('div', { class: 'chips' }, mate.work.map((w) => h('span', {}, w)))],
    h('h3', {}, 'Helpers at the desk'),
    mate.helpers.length ? h('ul', { class: 'plain' }, mate.helpers.map((x) => h('li', {}, `${x.name} · ${x.kind}${x.item ? ` · ${x.item}` : ''}`))) : muted('None'),
    h('h3', {}, 'Hears first'),
    hears.length ? h('ol', { class: 'hear' }, hears.slice(0, 3).map((x) => h('li', {}, x))) : muted('Nobody else is in the room'),
    recent.length > 0 && [h('h3', {}, 'Just now'), recent.map((m) => h('div', { class: 'msg' }, h('b', {}, `${m.from} → ${m.to ?? 'everyone'}`), h('div', {}, m.text)))],
    h(
      'div',
      { class: 'actions' },
      act.open && h('button', { class: 'primary', onclick: () => act.open?.(mate) }, 'Open conversation'),
      mate.desk.pinned && h('button', { onclick: () => act.unpin(mate.handle) }, 'Let loom place it'),
    ),
  );
}
