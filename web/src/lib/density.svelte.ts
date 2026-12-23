/** LOOM-574: compact or comfortable rows, kept in this browser (`data-density` on the root; tokens.css reads it). */
export type Density = 'comfortable' | 'compact';

const KEY = 'loom-density';

function read(): Density {
  try {
    return localStorage.getItem(KEY) === 'compact' ? 'compact' : 'comfortable';
  } catch {
    return 'comfortable';
  }
}

export const density = $state({ mode: read() });

export function applyDensity() {
  const root = document.documentElement;
  if (density.mode === 'compact') root.dataset.density = 'compact';
  else delete root.dataset.density;
}

export function setDensity(mode: Density) {
  density.mode = mode;
  try {
    localStorage.setItem(KEY, mode);
  } catch {
    // private mode
  }
  applyDensity();
}
