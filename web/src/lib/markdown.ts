import { api } from './api';
import type { RenderedText } from './types';

/** Asks and messages are rendered by the server's one Markdown renderer (pulldown-cmark + ammonia). Every text a
 *  page shows in the same tick goes in one request; a text never changes, so each is rendered once per page load. */
const cache = new Map<string, Promise<RenderedText>>();
const CACHE_MAX = 2000;
type Wait = { text: string; cut?: number; done: (r: RenderedText) => void; fail: (e: unknown) => void };
let queue: Wait[] = [];

/** The server takes up to 600 texts in one call. */
const BATCH = 500;

function flush() {
  const all = queue;
  queue = [];
  for (let i = 0; i < all.length; i += BATCH) {
    const batch = all.slice(i, i + BATCH);
    api.render(batch.map(({ text, cut }) => (cut ? { text, cut } : { text }))).then(
      (out) => batch.forEach((w, j) => w.done(out[j])),
      (e) => batch.forEach((w) => w.fail(e)),
    );
  }
}

export function render(text: string, cut?: number): Promise<RenderedText> {
  const key = `${cut ?? 0}\n${text}`;
  let hit = cache.get(key);
  if (!hit) {
    if (cache.size >= CACHE_MAX) cache.clear();
    hit = new Promise<RenderedText>((done, fail) => {
      if (!queue.length) queueMicrotask(flush);
      queue.push({ text, cut, done, fail });
    });
    hit.catch(() => cache.delete(key));
    cache.set(key, hit);
  }
  return hit;
}
