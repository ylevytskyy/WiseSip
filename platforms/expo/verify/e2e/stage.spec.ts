import { expect, test } from '@playwright/test';
import { compareRegion, dynamicMasks, LIMIT, lookStates, openState, stage } from './compare';

test.describe('stage', () => {
  for (const { name, theme, lang } of lookStates) {
    test(`the stage of ${name} is within 2% of the picture`, async ({ page }) => {
      await openState(page, name, { theme, lang });
      const share = await compareRegion(page, name, stage, await dynamicMasks(page), 'stage');
      console.log(`stage ${name}: ${(share * 100).toFixed(3)} %`);
      expect(share).toBeLessThanOrEqual(LIMIT);
    });
  }

  test('an idle phone offers the Ready to call hero with five capability chips', async ({ page }) => {
    await openState(page, 'idle');
    const centre = page.getByTestId('stage');
    await expect(centre.getByText('Ready to call', { exact: true })).toBeVisible();
    for (const chip of ['H.264 video', 'G.711 audio', 'Hold', 'DTMF', 'UDP · TCP']) await expect(centre.getByText(chip, { exact: true })).toBeVisible();
  });

  test('a held video call shows the pause disc and a Resume button', async ({ page }) => {
    await openState(page, 'hold');
    await expect(page.getByTestId('stage').getByText('Resume', { exact: true }).first()).toBeVisible();
    await expect(page.getByTestId('stage').getByText('On hold', { exact: true }).first()).toBeVisible();
  });

  test('the glass look is the default and capture=flat draws without it', async ({ page }) => {
    await openState(page, 'audio-call', { flat: false });
    await expect(page.getByTestId('shell')).toHaveAttribute('data-capture', 'glass');
    await openState(page, 'audio-call');
    await expect(page.getByTestId('shell')).toHaveAttribute('data-capture', 'flat');
  });
});
