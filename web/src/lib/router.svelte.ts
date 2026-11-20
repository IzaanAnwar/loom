/** The current URL; every view reads it, so back, forward and deep links all work. */
export const route = $state({ path: location.pathname, search: location.search });

/** How many in-app pages are behind this one; 0 on a page opened from outside (a link, a new tab). */
const depth = () => (history.state as { depth?: number } | null)?.depth ?? 0;

function sync() {
  route.path = location.pathname;
  route.search = location.search;
}

window.addEventListener('popstate', sync);

export function navigate(to: string, replace = false) {
  if (replace) history.replaceState({ depth: depth() }, '', to);
  else history.pushState({ depth: depth() + 1 }, '', to);
  sync();
}

/** Back to the previous in-app page, or to `fallback` when this page was opened directly. */
export function back(fallback = '/') {
  if (depth() > 0) history.back();
  else navigate(fallback, true);
}

/** `onclick` for an in-app `<a href>`: no reload; modifier clicks and new tabs behave as links do. */
export function link(e: MouseEvent) {
  const a = e.currentTarget as HTMLAnchorElement;
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || a.target) return;
  e.preventDefault();
  e.stopPropagation();
  navigate(a.getAttribute('href') ?? '/');
}

export const workPath = (id: string) => `/work/${encodeURIComponent(id)}`;
export const runPath = (id: string) => `/runs/${encodeURIComponent(id)}`;
export const decisionPath = (id: string) => `/decisions/${encodeURIComponent(id)}`;
export const docPath = (path: string) => `/docs?path=${encodeURIComponent(path).replace(/%2F/g, '/')}`;
export const sessionPath = (id: string) => `/sessions/${encodeURIComponent(id)}`;

/** The id in `/work/:id`, `/runs/:id` or `/decisions/:id`, when the path is one of those. */
export function param(prefix: 'work' | 'runs' | 'decisions' | 'sessions'): string | null {
  const m = route.path.match(new RegExp(`^/${prefix}/([^/]+)$`));
  return m ? decodeURIComponent(m[1]) : null;
}
