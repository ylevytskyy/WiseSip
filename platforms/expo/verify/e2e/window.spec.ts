import { expect, test } from '@playwright/test';
import { compareRegion, dynamicMasks, LIMIT, lookStates, openState, tileStates, type Region } from './compare';

const window: Region = { x: 0, y: 0, width: 1180, height: 760 };
// The pulse rings of a ringing call (240x230 around the 120 px avatar at 590,263) leave the avatar itself in view.
const rings: Region[] = [
  { x: 470, y: 148, width: 240, height: 55 },
  { x: 470, y: 323, width: 240, height: 55 },
  { x: 470, y: 203, width: 60, height: 120 },
  { x: 650, y: 203, width: 60, height: 120 },
];

test.describe('whole window', () => {
  for (const { name, theme, lang } of [...lookStates, ...tileStates]) {
    test(`the whole window of ${name} is within 2% of the macOS picture`, async ({ page }) => {
      await openState(page, name, { theme, lang });
      const masks = [...(await dynamicMasks(page)), ...(name === 'incoming' ? rings : [])];
      const share = await compareRegion(page, name, window, masks, 'window');
      console.log(`window ${name}: ${(share * 100).toFixed(3)} %`);
      expect(share).toBeLessThanOrEqual(LIMIT);
    });
  }
});
