import { defineConfig } from '@playwright/test';

// The test page (`pnpm build:harness`) on a static server, headless: screenshots of fixed rooms (`office.spec.ts`)
// and the frame-rate check (`office.perf.ts`). `OFFICE_BROWSER=webkit` runs them in WebKit, the engine the Mac
// app's web view uses; the default is Chrome (`OFFICE_CHROME` picks its channel).
const port = Number(process.env.OFFICE_PORT ?? 4179);
// the built test pages; `OFFICE_DIST` keeps two runs in one checkout apart (with their own port, so vite's
// one-preview-per-project lock is bypassed)
const dist = process.env.OFFICE_DIST ?? 'dist-harness';
const webkit = process.env.OFFICE_BROWSER === 'webkit';

export default defineConfig({
  testDir: 'e2e',
  testMatch: ['**/*.spec.ts', '**/*.perf.ts'],
  workers: 1,
  // CI draws in software, many times slower than a Mac's GPU: the same steps get more time there
  timeout: process.env.CI ? 120_000 : 30_000,
  expect: { timeout: process.env.CI ? 25_000 : 5_000 },
  reporter: [['list']],
  webServer: { command: `vite preview --mode harness --outDir ${dist} --host 127.0.0.1 --port ${port} --strictPort --bypass-lock`, port, reuseExistingServer: false },
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    browserName: webkit ? 'webkit' : 'chromium',
    channel: webkit ? undefined : (process.env.OFFICE_CHROME ?? 'chromium'),
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 2,
    launchOptions: webkit ? {} : { args: ['--ignore-gpu-blocklist', '--enable-gpu-rasterization'] },
  },
});
