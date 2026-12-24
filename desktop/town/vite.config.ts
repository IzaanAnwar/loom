import { defineConfig } from 'vitest/config';

// The office for the desktop apps: relative paths, so an app serves `dist` from its bundle under its own scheme.
// `--mode harness` also builds the test pages (a fake bridge and fixed rooms; the app's page over a fake bridge)
// into `dist-harness` (or `OFFICE_DIST`, so two runs in one checkout keep apart); the apps never ship them.
export default defineConfig(({ mode }) => ({
  base: './',
  build: {
    outDir: mode === 'harness' ? (process.env.OFFICE_DIST ?? 'dist-harness') : 'dist',
    assetsDir: 'assets',
    emptyOutDir: true,
    target: 'es2022',
    // three.js is one ~650 kB chunk, read from the app's own disk
    chunkSizeWarningLimit: 800,
    rollupOptions: { input: mode === 'harness' ? ['index.html', 'harness.html', 'app.html'] : ['index.html'] },
  },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
}));
