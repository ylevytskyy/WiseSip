import { expect, test } from '@playwright/test';
import { mkdirSync, writeFileSync } from 'fs';
import { join, resolve } from 'path';
import { dynamicMasks, editorStates, lookStates, openState, screenshot, tileStates, type Region } from './compare';

// Captures the 12 look states of the web build, full 1180 x 760 page, as the reference pictures of the .NET demo, plus the
// dynamic rectangles of each capture (masks.json). Skipped unless CAPTURE_DOTNET_REFS=1. DOTNET_REFS_DIR redirects the output
// (the stability check writes a second run elsewhere).
const repo = resolve(__dirname, '..', '..', '..', '..');
// The pulse rings of the incoming overlay, as in incoming.spec.ts (240x230 around the 120 px avatar at 590,263).
const rings: Region[] = [
  { x: 470, y: 148, width: 240, height: 55 },
  { x: 470, y: 323, width: 240, height: 55 },
  { x: 470, y: 203, width: 60, height: 120 },
  { x: 650, y: 203, width: 60, height: 120 },
];
const outDir = process.env.DOTNET_REFS_DIR ?? join(repo, 'specs', 'dotnet-demo', 'reference');

const states = [
  ...lookStates,
  ...tileStates,
  ...editorStates.map((name) => ({ name, lang: name.endsWith('uk') ? ('uk' as const) : ('en' as const) })),
];

test.describe('dotnet demo reference pictures', () => {
  test.skip(process.env.CAPTURE_DOTNET_REFS !== '1', 'set CAPTURE_DOTNET_REFS=1 to capture');

  test('captures the 12 states at 1180x760 with their masks', async ({ page }) => {
    mkdirSync(outDir, { recursive: true });
    const masks: Record<string, Region[]> = {};
    for (const { name, theme, lang } of states) {
      await openState(page, name, { theme, lang });
      masks[name] = name === 'incoming' ? [...(await dynamicMasks(page)), ...rings] : await dynamicMasks(page);
      const png = await screenshot(page);
      expect([png.width, png.height], name).toEqual([1180, 760]);
      writeFileSync(join(outDir, name + '.png'), await page.screenshot());
    }
    expect(Object.keys(masks)).toHaveLength(12);
    writeFileSync(join(outDir, 'masks.json'), JSON.stringify(masks, null, 2) + '\n');
  });
});
