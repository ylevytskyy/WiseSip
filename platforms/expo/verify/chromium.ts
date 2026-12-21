// Which headless Chromium the Playwright runs use. Playwright wants the build named in its browsers.json; when that build
// is not installed but an older `chromium_headless_shell-<n>` is (this machine has 1243 while @playwright/test 1.65.2
// wants 1255), the newest installed one is used, so a run never has to download a browser. PW_CHROMIUM_EXECUTABLE
// names one outright.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join } from 'node:path';

function browsersDir(): string {
  const set = process.env.PLAYWRIGHT_BROWSERS_PATH;
  if (set && set !== '0') return set;
  if (process.platform === 'darwin') return join(homedir(), 'Library', 'Caches', 'ms-playwright');
  if (process.platform === 'win32') return join(process.env.LOCALAPPDATA ?? homedir(), 'ms-playwright');
  return join(homedir(), '.cache', 'ms-playwright');
}

/** The `chrome-headless-shell` binary under `dir`, one or two levels down. */
function shellIn(dir: string): string | undefined {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    for (const name of ['chrome-headless-shell', 'chrome-headless-shell.exe']) {
      const path = join(dir, entry.name, name);
      if (existsSync(path)) return path;
    }
  }
  return undefined;
}

/** The executable to launch, or undefined for Playwright's own choice (its build is installed). */
export function chromiumExecutable(): string | undefined {
  if (process.env.PW_CHROMIUM_EXECUTABLE) return process.env.PW_CHROMIUM_EXECUTABLE;
  const root = browsersDir();
  if (!existsSync(root)) return undefined;
  const manifest = JSON.parse(readFileSync(join(dirname(require.resolve('playwright-core/package.json')), 'browsers.json'), 'utf8')) as {
    browsers: { name: string; revision: string }[];
  };
  const wanted = manifest.browsers.find((b) => b.name === 'chromium-headless-shell')?.revision;
  if (wanted && existsSync(join(root, `chromium_headless_shell-${wanted}`))) return undefined;
  const installed = readdirSync(root)
    .map((name) => /^chromium_headless_shell-(\d+)$/.exec(name))
    .filter((m): m is RegExpExecArray => m !== null)
    .sort((a, b) => Number(b[1]) - Number(a[1]));
  for (const match of installed) {
    const shell = shellIn(join(root, match[0]));
    if (shell) return shell;
  }
  return undefined;
}
