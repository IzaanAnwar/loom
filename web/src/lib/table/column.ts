import type { Snippet } from 'svelte';

/** One column of a `DataTable`: what it sorts by (`value`), what the filter searches (`text`, else `value`), and how
 *  a cell renders (`cell`, else the text). */
export type Column<T> = {
  key: string;
  label: string;
  value: (r: T) => string | number | null | undefined;
  text?: (r: T) => string;
  cell?: Snippet<[T]>;
  align?: 'left' | 'right';
  width?: string;
  sortable?: boolean;
  /** As narrow as its content: numbers and short states sit next to the wide column. */
  fit?: boolean;
};
