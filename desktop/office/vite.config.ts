import { defineConfig } from 'vitest/config';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// The office for the desktop apps: relative paths, so an app serves `dist` from its bundle under its own scheme.
// `--mode harness` also builds the test page (a fake bridge and fixed rooms) into `dist-harness`; the apps never
// ship it.
export default defineConfig(({ mode }) => ({
  plugins: [svelte()],
  base: './',
  build: {
    outDir: mode === 'harness' ? 'dist-harness' : 'dist',
    assetsDir: 'assets',
    emptyOutDir: true,
    target: 'es2022',
    // three.js is one ~650 kB chunk, read from the app's own disk
    chunkSizeWarningLimit: 800,
    rollupOptions: { input: mode === 'harness' ? ['index.html', 'harness.html'] : ['index.html'] },
  },
  test: { include: ['src/**/*.test.ts'], environment: 'node' },
}));
