import { api } from './api';
import type { Priority, WorkCard } from './types';
import type { SavedView } from './types';

export type Layout = 'board' | 'list';
export type Grouping = 'none' | 'repo' | 'person' | 'session' | 'priority' | 'state';
export const GROUPINGS: Grouping[] = ['none', 'repo', 'person', 'session', 'priority'];
export const FILTER_KEYS = ['q', 'repo', 'person', 'session', 'label', 'quick'] as const;
export type FilterKey = (typeof FILTER_KEYS)[number];

const ORDER_KEY = 'loom-board-order';
const PRIORITY_RANK: Record<Priority, number> = { urgent: 0, high: 1, medium: 2, low: 3, none: 4 };

function readOrder(): Record<string, string[]> {
  try {
    return JSON.parse(localStorage.getItem(ORDER_KEY) ?? '{}') as Record<string, string[]>;
  } catch {
    return {};
  }
}

/** Saved views (shared on this laptop through the server) and the hand order of cards in each column. */
class Views {
  saved = $state<SavedView[]>([]);
  #order = $state<Record<string, string[]>>(readOrder());
  #loaded: Promise<void> | undefined;

  load(): Promise<void> {
    this.#loaded ??= api
      .views()
      .then((v) => void (this.saved = v))
      .catch(() => void (this.saved = []));
    return this.#loaded;
  }

  async save(next: SavedView[]) {
    const before = this.saved;
    this.saved = next;
    try {
      this.saved = await api.saveViews(next);
    } catch (e) {
      this.saved = before;
      throw e;
    }
  }

  /** Cards of one column: hand-placed first in their order, the rest by priority, then newest. */
  sorted(state: string, cards: WorkCard[]): WorkCard[] {
    const hand = this.#order[state] ?? [];
    const at = new Map(hand.map((id, i) => [id, i]));
    return [...cards].sort((a, b) => {
      const ia = at.get(a.id);
      const ib = at.get(b.id);
      if (ia !== undefined || ib !== undefined) return (ia ?? Infinity) - (ib ?? Infinity);
      return PRIORITY_RANK[a.priority] - PRIORITY_RANK[b.priority] || b.created_at.localeCompare(a.created_at);
    });
  }

  /** Remembers a column's order after a drop: the dropped ids lead, other remembered ids keep their place. */
  place(state: string, ids: string[]) {
    const rest = (this.#order[state] ?? []).filter((id) => !ids.includes(id));
    this.#order = { ...this.#order, [state]: [...ids, ...rest].slice(0, 500) };
    try {
      localStorage.setItem(ORDER_KEY, JSON.stringify(this.#order));
    } catch {
      // private mode: the order lasts for this tab
    }
  }
}

export const views = new Views();
