/**
 * Scores `text` against `query` as an in-order subsequence, case-insensitively: a hit at a word start or
 * right after the previous hit scores more. Returns -1 when the query isn't a subsequence.
 */
export function fuzzy(query: string, text: string): number {
  const q = query.toLowerCase();
  if (!q) return 0;
  const t = text.toLowerCase();
  const whole = t.indexOf(q);
  if (whole >= 0) return 1000 - whole - (t.length - q.length) / 100;
  let score = 0;
  let last = -2;
  let at = 0;
  for (const ch of q) {
    const i = t.indexOf(ch, at);
    if (i < 0) return -1;
    const wordStart = i === 0 || /[\s\-_/:.]/.test(t[i - 1]);
    score += (i === last + 1 ? 6 : 1) + (wordStart ? 8 : 0);
    last = i;
    at = i + 1;
  }
  return score - t.length / 100;
}
