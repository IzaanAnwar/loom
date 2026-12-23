import { defineConfig } from '@playwright/test';

// The test page (`pnpm build:harness`) on a static server, in headless Chrome: screenshots of fixed rooms
// (`office.spec.ts`) and the frame-rate check (`office.perf.ts`).
const port = Number(process.env.OFFICE_PORT ?? 4179);

export default defineConfig({
  testDir: 'e2e',
  testMatch: ['**/*.spec.ts', '**/*.perf.ts'],
  workers: 1,
  reporter: [['list']],
  webServer: { command: `vite preview --mode harness --outDir dist-harness --host 127.0.0.1 --port ${port} --strictPort`, port, reuseExistingServer: false },
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    channel: process.env.OFFICE_CHROME ?? 'chromium',
    viewport: { width: 1440, height: 900 },
    deviceScaleFactor: 2,
    launchOptions: { args: ['--ignore-gpu-blocklist', '--enable-gpu-rasterization'] },
  },
});
