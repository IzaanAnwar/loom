/** One line of a before/after pair: in both, only before (removed), or only after (added). */
export interface DiffRow {
  side: 'both' | 'before' | 'after';
  text: string;
}

/** Past this many lines a side, every line is marked changed instead of aligned (the LCS table is n × m). */
const ALIGN_MAX = 400;

/** A line diff by longest common subsequence, in reading order: what stayed, what went, what came. */
export function diffLines(before: string, after: string): DiffRow[] {
  const a = before.split('\n');
  const b = after.split('\n');
  if (a.length > ALIGN_MAX || b.length > ALIGN_MAX) {
    return [...a.map((text) => ({ side: 'before' as const, text })), ...b.map((text) => ({ side: 'after' as const, text }))];
  }
  const lcs: number[][] = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--) {
    for (let j = b.length - 1; j >= 0; j--) {
      lcs[i][j] = a[i] === b[j] ? lcs[i + 1][j + 1] + 1 : Math.max(lcs[i + 1][j], lcs[i][j + 1]);
    }
  }
  const out: DiffRow[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      out.push({ side: 'both', text: a[i] });
      i++;
      j++;
    } else if (lcs[i + 1][j] >= lcs[i][j + 1]) {
      out.push({ side: 'before', text: a[i++] });
    } else {
      out.push({ side: 'after', text: b[j++] });
    }
  }
  while (i < a.length) out.push({ side: 'before', text: a[i++] });
  while (j < b.length) out.push({ side: 'after', text: b[j++] });
  return out;
}
