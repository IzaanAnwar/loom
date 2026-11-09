/** `search` with each key in `patch` set, or removed when its value is empty; returns "" or "?a=b". */
export function withParams(search: string, patch: Record<string, string | null | undefined>): string {
  const q = new URLSearchParams(search);
  for (const [k, v] of Object.entries(patch)) {
    if (v) q.set(k, v);
    else q.delete(k);
  }
  const s = q.toString();
  return s ? `?${s}` : '';
}
