import { defineConfig } from '@playwright/test';

import { chromiumExecutable } from './chromium';

// The Expo Messenger's web build (platforms/expo/messenger), exported with the automation flag so the page query is read
// (seed, account, appearance, lang) and the simulated phone is reachable from a test (window.wisesipMessenger.phone).
// Parallel runs each set their own PW_MESSENGER_PORT and MESSENGER_DIST_DIR.
const port = Number(process.env.PW_MESSENGER_PORT ?? 8097);
const dist = process.env.MESSENGER_DIST_DIR ?? 'dist';

export default defineConfig({
  testDir: './e2e/messenger',
  timeout: 60_000,
  workers: 1,
  reporter: [['list']],
  use: {
    baseURL: `http://127.0.0.1:${port}`,
    deviceScaleFactor: 1,
    launchOptions: { executablePath: chromiumExecutable() },
  },
  webServer: {
    command:
      `cd ../messenger && EXPO_PUBLIC_WISESIP_AUTOMATION=1 npx expo export -p web --output-dir ${dist} ` +
      `&& node ../verify/scripts/serve-dist.mjs ${port} ${dist}`,
    url: `http://127.0.0.1:${port}`,
    reuseExistingServer: false,
    timeout: 300_000,
  },
});
