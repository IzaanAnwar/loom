import { defineConfig } from '@playwright/test';

/** The team hub's pages against a mocked hub API (tests/hub/demo.ts), on the vite dev server. */
const port = Number(process.env.HUB_UI_PORT ?? 5179);

export default defineConfig({
  testDir: 'tests/hub',
  workers: 1,
  reporter: [['list']],
  use: { baseURL: `http://127.0.0.1:${port}`, viewport: { width: 1440, height: 900 } },
  webServer: { command: `npx vite --port ${port} --strictPort --host 127.0.0.1`, url: `http://127.0.0.1:${port}/hub/`, reuseExistingServer: true },
});
