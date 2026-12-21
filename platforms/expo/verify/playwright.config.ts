import { defineConfig } from '@playwright/test';

import { chromiumExecutable } from './chromium';

// Parallel runs (several slices at once) each set their own PW_PORT and DIST_DIR.
const port = Number(process.env.PW_PORT ?? 8099);
const dist = process.env.DIST_DIR ?? 'dist';

export default defineConfig({
  testDir: './e2e',
  // The messenger's specs run under playwright.messenger.config.ts, against its own web build.
  testIgnore: 'messenger/**',
  timeout: 60_000,
  workers: 1,
  reporter: [['list']],
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    viewport: { width: 1180, height: 760 },
    deviceScaleFactor: 1,
    // System means the OS scheme; the earlier specs expect the dark the app had before the menu, so the browser says dark.
    colorScheme: 'dark',
    launchOptions: { executablePath: chromiumExecutable() },
  },
  webServer: {
    command: `cd ../wise_sip_demo && npx expo export -p web --output-dir ${dist} && node ../verify/scripts/serve-dist.mjs ${port} ${dist}`,
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: false,
    timeout: 300_000,
  },
});
