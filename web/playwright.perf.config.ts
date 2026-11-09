import { defineConfig } from '@playwright/test';

const port = Number(process.env.LOOM_E2E_PORT ?? 7979);

export default defineConfig({
  testDir: 'tests/perf',
  testMatch: '**/*.perf.ts',
  globalSetup: './tests/e2e/setup.ts',
  workers: 1,
  reporter: [['list']],
  use: { baseURL: `http://127.0.0.1:${port}`, viewport: { width: 1440, height: 900 } },
});
