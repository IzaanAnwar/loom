/** The hub's addresses: `/hub/<page>`, `/hub/board/TEAM-12` (a card open) and `/hub/board/<person>/<ITEM-ID>` (one
 *  person's laptop item). The old `#board/TEAM-12` and `#<page>` forms still read, then rewrite to these. */

export type Page = 'overview' | 'board' | 'people' | 'insights' | 'inbox' | 'settings';
export const PAGE_IDS: Page[] = ['overview', 'board', 'people', 'insights', 'inbox', 'settings'];

export type Target = { kind: 'card'; id: string } | { kind: 'item'; person: string; id: string };
export interface Route {
  page: Page;
  target: Target | null;
}

const KEY = /^[A-Za-z][A-Za-z0-9]*-\d+$/;
const PERSON = /^[A-Za-z0-9._~@-]+$/;
const isPage = (s: string | undefined): s is Page => PAGE_IDS.includes(s as Page);

function decode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

function fromSegments(parts: string[]): Route | null {
  const [page, a, b, ...rest] = parts.map(decode);
  if (!isPage(page) || rest.length) return null;
  if (page !== 'board' || a === undefined) return a === undefined ? { page, target: null } : null;
  if (b === undefined) return KEY.test(a) ? { page, target: { kind: 'card', id: a } } : null;
  return PERSON.test(a) && KEY.test(b) ? { page, target: { kind: 'item', person: a, id: b } } : null;
}

/** The route a location names; `legacy` when it came from the old hash form and the address should be rewritten. */
export function parse(pathname: string, hash: string): Route & { legacy: boolean } {
  const fromHash = hash.length > 1 ? fromSegments(hash.slice(1).split('/')) : null;
  if (fromHash) return { ...fromHash, legacy: true };
  const parts = pathname.replace(/^\/hub\/?/, '').split('/').filter(Boolean);
  return { ...(fromSegments(parts) ?? { page: 'overview', target: null }), legacy: false };
}

const seg = (s: string) => encodeURIComponent(s).replace(/%40/g, '@');

export function pathOf(r: Route): string {
  const t = r.target;
  if (!t) return `/hub/${r.page}`;
  return t.kind === 'card' ? `/hub/board/${seg(t.id)}` : `/hub/board/${seg(t.person)}/${seg(t.id)}`;
}
