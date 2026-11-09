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

export function apply() {
  const root = document.documentElement;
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
