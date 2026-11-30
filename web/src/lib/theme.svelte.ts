export type ThemeMode = 'system' | 'light' | 'dark';

const KEY = 'loom-theme';

function read(): ThemeMode {
  try {
    const v = localStorage.getItem(KEY);
    return v === 'light' || v === 'dark' ? v : 'system';
  } catch {
    return 'system';
  }
}

export const theme = $state({ mode: read() });

/** A theme switch repaints at once: transitions are off for two frames, so nothing fades half way (rule 13). */
function still(root: HTMLElement) {
  root.classList.add('theme-switching');
  requestAnimationFrame(() => requestAnimationFrame(() => root.classList.remove('theme-switching')));
}
let watching = false;

export function apply() {
  const root = document.documentElement;
  still(root);
  if (!watching && typeof matchMedia === 'function') {
    watching = true;
    matchMedia('(prefers-color-scheme: dark)').addEventListener('change', () => still(root));
  }
  if (theme.mode === 'system') delete root.dataset.theme;
  else root.dataset.theme = theme.mode;
}

export function cycleTheme() {
  setTheme(theme.mode === 'system' ? 'light' : theme.mode === 'light' ? 'dark' : 'system');
}

export function setTheme(mode: ThemeMode) {
  theme.mode = mode;
  try {
    localStorage.setItem(KEY, theme.mode);
  } catch {
    // private mode
  }
  apply();
}
