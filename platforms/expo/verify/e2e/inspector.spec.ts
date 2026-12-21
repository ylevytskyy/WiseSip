import { expect, test } from '@playwright/test';
import { compareRegion, dynamicMasks, LIMIT, logDir, lookStates, openState, type Region } from './compare';

/** The inspector pane inside its left hairline: x 893 to 1179 of the 1180 x 760 window. */
const pane: Region = { x: 893, y: 0, width: 287, height: 760 };

/** Height of the cards band of the states with a running call (two charts, or four with the packet table). */
const bands: Record<string, number> = { 'audio-call': 190, 'video-call': 345, hold: 345 };

test.describe('inspector', () => {
  for (const { name, theme, lang } of lookStates) {
    test(`the inspector of ${name} is within 2% of the picture`, async ({ page }) => {
      await openState(page, name, { theme, lang });
      const masks = await dynamicMasks(page);
      const share = await compareRegion(page, name, pane, masks, 'inspector');
      console.log(`inspector ${name}: ${(share * 100).toFixed(3)} %`);
      expect(share).toBeLessThanOrEqual(LIMIT);
      // Over a call the events well is mostly empty, so the cards above it must hold the limit on their own.
      const band = bands[name];
      if (band === undefined) return;
      const cards = await compareRegion(page, name, { ...pane, height: band }, masks, 'inspector-cards');
      console.log(`inspector ${name} cards band: ${(cards * 100).toFixed(3)} %`);
      expect(cards).toBeLessThanOrEqual(LIMIT);
    });
  }

  test('the idle card of a ringing phone lists video, audio and source', async ({ page }) => {
    await openState(page, 'incoming');
    const inspector = page.getByTestId('inspector');
    await expect(inspector).toContainText('H.264 · 640×480 · 15 fps');
    await expect(inspector).toContainText('G.711 · 8 kHz');
    await expect(inspector).toContainText('Test pattern and tone');
    await expect(inspector).toContainText('Live counters and charts appear here during a call.');
    await page.screenshot({ path: logDir + '/incoming.inspector-idle.png', clip: { x: 893, y: 0, width: 287, height: 760 } });
  });

  test('the events header counts the entries', async ({ page }) => {
    await openState(page, 'video-call');
    await expect(page.getByTestId('events-count')).toHaveText('6');
    await openState(page, 'hold');
    await expect(page.getByTestId('events-count')).toHaveText('7');
  });
});
