import { navigate, route } from './router.svelte';
import { withParams } from './query';
import type { Horizon, Stage } from './types';

export type PropertyKind = 'status' | 'priority' | 'assignee' | 'label';

/** App-wide overlays: one of each at a time, opened by keys, the palette or a click. */
class Ui {
  palette = $state(false);
  help = $state(false);
  /** The phone navigation menu is open: it takes Esc before any page does. */
  nav = $state(false);
  /** The new-item drawer; `horizon` defaults to now (the board), the Planned page asks for next. */
  create = $state<{ state: 'backlog' | 'todo'; parent?: string; horizon?: Horizon } | null>(null);
  /** The property menu for `s`, `p`, `a` and `l`: which property, on which item. */
  menu = $state<{ kind: PropertyKind; id: string } | null>(null);
  /** The item the keyboard is on (board card, list row), for the property keys and Enter. */
  focused = $state<string | null>(null);
  /** Done without evidence: the owner accepts the item as done, with a reason. */
  accept = $state<{ id: string; title: string; stage: Stage } | null>(null);
  /** The search preview drawer: a session moment, an answer, a report or a doc section, with the words to mark. */
  preview = $state<{ id: string; terms: string[] } | null>(null);
  /** The search box of the current page, so `/` can focus it. */
  search: HTMLInputElement | null = null;

  /** The item in the right-side peek panel: `?peek=ITEM-n` on any page, so back and forward work. */
  get peek(): string | null {
    return new URLSearchParams(route.search).get('peek');
  }

  openPeek(id: string) {
    const open = this.peek;
    if (open === id) return;
    navigate(`${route.path}${withParams(route.search, { peek: id })}`, open !== null);
  }

  closePeek() {
    if (this.peek === null) return;
    navigate(`${route.path}${withParams(route.search, { peek: null })}`, true);
  }

  /** Any overlay that owns the keyboard. */
  get modal(): boolean {
    return this.palette || this.nav || !!this.preview || !!this.create || !!this.menu || !!this.accept || !!document.querySelector('dialog[open]');
  }
}

export const ui = new Ui();
