import { expect, type Page } from '@playwright/test';
import { mkdirSync, readFileSync, writeFileSync } from 'fs';
import { join, resolve } from 'path';
import pixelmatch from 'pixelmatch';
import { PNG } from 'pngjs';

export interface Region {
  x: number;
  y: number;
  width: number;
  height: number;
}

const repo = resolve(__dirname, '..', '..', '..', '..');
export const referenceDir = join(repo, 'specs', 'expo-sample', 'reference');
export const logDir = join(repo, '.logs', 'expo-sample');

export const sidebar: Region = { x: 0, y: 0, width: 272, height: 760 };
export const stage: Region = { x: 272, y: 0, width: 620, height: 760 };
export const inspector: Region = { x: 892, y: 0, width: 288, height: 760 };

/** One look test case: the reference picture (and the launch of its state, `launches`) and the address options. */
export interface LookState {
  name: string;
  theme?: 'dark' | 'light';
  lang?: 'en' | 'uk' | 'pl';
}

/** The states that have a current macOS picture, each within 2%; the several-calls states are in tileStates. */
export const lookStates: LookState[] = [
  { name: 'idle' },
  { name: 'idle-light', theme: 'light' },
  { name: 'idle-uk', lang: 'uk' },
  { name: 'audio-call' },
  { name: 'video-call' },
  { name: 'hold' },
  { name: 'incoming' },
  { name: 'accounts-main' },
];

/** The several-calls states (reference pictures of the demo's WISESIP_DEMO_PREVIEW_TILES=2 and =4). */
export const tileStates: LookState[] = [
  { name: 'two-calls' },
  { name: 'merged' },
];

/** The account editor sheet (660 x 534), centred in the 1180 x 760 window; the pictures of it are of the sheet alone. */
export const sheet: Region = { x: 260, y: 113, width: 660, height: 534 };

/** The states of the account editor: three saved profiles of the test PBX (Alice and Bob on, Spare off), the sheet open. */
export const editorStates = ['accounts-editor-en', 'accounts-editor-uk'] as const;

export const LIMIT = 0.02;

/**
 * Second gate per compared region: the mean absolute channel difference (0 to 255, over R, G and B of the unmasked pixels).
 * pixelmatch at threshold 0.1 counts a pixel as different only when its colour moves by about 10 % in YIQ, so a uniform
 * shift of every channel by 20/255 passes with 0 differing pixels; the mean difference sees it as 20.
 * Measured over every spec (anti-aliasing and font differences): 1.1 to 3.9, the largest being hold.inspector-cards (3.92).
 * 8 leaves about 2x headroom over that and stays well under a 20 shift.
 */
export const MEAN_LIMIT = 8;

/** The frozen clock of every look state: 2026-01-01 07:05:13 local time. */
const CLOCK = '2026-01-01T07:05:13';
const ONE = '1001:test1001';
const SECOND = ONE + ',1003:test1003';
// The steps of the references (scripts/capture-macos-references.sh), without its trailing screenshot and 40 s wait; the far end
// 1003 auto-answers, and for `incoming` it calls 1001 6 s in. `preview` is WISESIP_DEMO_PREVIEW_TILES.
const call = (dial: string) => `wait=3,${dial}=1003,wait-calls=1,wait=4`;
export const EDITOR_PROFILES = 'Alice (1171):1171:test1171:on,Bob (1172):1172:test1172:on,Spare (1173):1173:test1173:off';
const launches: Record<string, { accounts?: string; profiles?: string; editor?: boolean; script: string; preview?: number; incoming?: string }> = {
  'accounts-editor-en': { profiles: EDITOR_PROFILES, editor: true, script: 'wait=4' },
  'accounts-editor-uk': { profiles: EDITOR_PROFILES, editor: true, script: 'wait=4' },
  idle: { accounts: ONE, script: 'wait=3' },
  'idle-light': { accounts: ONE, script: 'wait=3' },
  'idle-uk': { accounts: ONE, script: 'wait=3' },
  'audio-call': { accounts: ONE, script: call('call-audio') },
  'video-call': { accounts: ONE, script: call('call') },
  hold: { accounts: ONE, script: call('call') + ',hold,wait=2' },
  incoming: { accounts: ONE, script: 'wait=8', incoming: '1003:6' },
  'accounts-main': { accounts: SECOND, script: 'wait=4' },
  'two-calls': { accounts: ONE, script: 'wait=3', preview: 2 },
  merged: { accounts: ONE, script: 'wait=3', preview: 4 },
};

/**
 * Opens the web build in a named look state, reached by the launch steps its macOS picture was captured with, on the frozen clock,
 * and waits until the script has run and the shell has drawn. Drawn flat (capture=flat) by default, as the in-app capture of the
 * pictures draws: no glass material, no video layer.
 */
export async function openState(
  page: Page,
  name: string,
  options: { theme?: 'dark' | 'light'; lang?: 'en' | 'uk' | 'pl'; flat?: boolean } = {},
): Promise<void> {
  const launch = launches[name];
  if (!launch) throw new Error('no launch for the state ' + name);
  const query = new URLSearchParams({ script: launch.script, clock: CLOCK });
  if (launch.accounts) query.set('accounts', launch.accounts);
  if (launch.profiles) query.set('profiles', launch.profiles);
  if (launch.editor) query.set('editor', '1');
  if (launch.preview) query.set('preview', String(launch.preview));
  if (launch.incoming) query.set('incoming', launch.incoming);
  query.set('theme', options.theme ?? 'dark');
  query.set('lang', options.lang ?? 'en');
  if (options.flat !== false) query.set('capture', 'flat');
  await page.goto('/?' + query.toString());
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  await page.evaluate(() => document.fonts.ready);
}

export async function screenshot(page: Page): Promise<PNG> {
  return PNG.sync.read(await page.screenshot());
}

export function pixel(png: PNG, x: number, y: number): [number, number, number] {
  const i = (y * png.width + x) * 4;
  return [png.data[i], png.data[i + 1], png.data[i + 2]];
}

/**
 * The rectangles of what changes from one capture to the next: call clocks, event times and the chart lines. Found in the
 * page by test id, so they follow the layout of each state.
 */
export async function dynamicMasks(page: Page): Promise<Region[]> {
  const masks: Region[] = [];
  for (const id of ['call-clock', 'event-time', 'spark']) {
    for (const item of await page.getByTestId(id).all()) {
      const box = await item.boundingBox();
      if (box) masks.push({ x: Math.floor(box.x), y: Math.floor(box.y), width: Math.ceil(box.width) + 1, height: Math.ceil(box.height) + 1 });
    }
  }
  return masks;
}

function crop(source: PNG, region: Region): PNG {
  const out = new PNG({ width: region.width, height: region.height });
  PNG.bitblt(source, out, region.x, region.y, region.width, region.height, 0, 0);
  return out;
}

function paint(png: PNG, mask: Region, region: Region): void {
  for (let y = mask.y - region.y; y < mask.y - region.y + mask.height; y++) {
    for (let x = mask.x - region.x; x < mask.x - region.x + mask.width; x++) {
      if (x < 0 || y < 0 || x >= png.width || y >= png.height) continue;
      const i = (y * png.width + x) * 4;
      png.data[i] = 255;
      png.data[i + 1] = 0;
      png.data[i + 2] = 255;
      png.data[i + 3] = 255;
    }
  }
}

export interface Measure {
  /** Differing pixels (pixelmatch, threshold 0.1) over the unmasked pixels, 0 to 1. */
  share: number;
  /** Mean absolute channel difference over the unmasked pixels, 0 to 255. */
  mean: number;
  diff: PNG;
}

/** Compares two pictures of `region`'s size; masks (page coordinates) are painted the same in both and left out of both numbers. */
export function measure(actual: PNG, reference: PNG, region: Region, masks: Region[] = []): Measure {
  for (const mask of masks) {
    paint(actual, mask, region);
    paint(reference, mask, region);
  }
  const diff = new PNG({ width: region.width, height: region.height });
  const differing = pixelmatch(actual.data, reference.data, diff.data, region.width, region.height, { threshold: 0.1 });
  const masked = masks.reduce((sum, m) => sum + m.width * m.height, 0);
  const unmasked = Math.max(1, region.width * region.height - masked);
  let total = 0;
  for (let i = 0; i < actual.data.length; i += 4) {
    total += Math.abs(actual.data[i] - reference.data[i]) + Math.abs(actual.data[i + 1] - reference.data[i + 1]) + Math.abs(actual.data[i + 2] - reference.data[i + 2]);
  }
  return { share: differing / unmasked, mean: total / (3 * unmasked), diff };
}

/** Whether a measurement passes both gates. */
export const withinLimits = (m: Pick<Measure, 'share' | 'mean'>): boolean => m.share <= LIMIT && m.mean <= MEAN_LIMIT;

/** The reference picture `name`, cropped to `region`. */
export function referenceCrop(name: string, region: Region): PNG {
  return crop(PNG.sync.read(readFileSync(join(referenceDir, name + '.png'))), region);
}

/**
 * The share (0 to 1) of pixels of `region` that differ between the page and the reference picture
 * `referenceName` (pixelmatch, threshold 0.1). Masked rectangles (page coordinates) are painted the same in both and
 * left out of the count. Also fails the calling test when the mean channel difference is over MEAN_LIMIT (see there).
 * Writes <name>.<region>.actual.png and .diff.png to .logs/expo-sample/.
 */
export async function compareRegion(
  page: Page,
  referenceName: string,
  region: Region,
  masks: Region[] = [],
  label = 'region',
  /** Where the reference picture's region starts, when it is not where the page's is (a picture of a sheet alone). */
  referenceRegion: Region = region,
): Promise<number> {
  const actual = crop(PNG.sync.read(await page.screenshot()), region);
  const reference = referenceCrop(referenceName, referenceRegion);
  const { share, mean, diff } = measure(actual, reference, region, masks);
  mkdirSync(logDir, { recursive: true });
  const base = join(logDir, referenceName + '.' + label);
  writeFileSync(base + '.actual.png', PNG.sync.write(actual));
  writeFileSync(base + '.diff.png', PNG.sync.write(diff));
  console.log(`colour ${referenceName}.${label}: mean ${mean.toFixed(3)}`);
  expect(mean, `mean channel difference of ${referenceName}.${label}`).toBeLessThanOrEqual(MEAN_LIMIT);
  return share;
}
