import { expect, test } from '@playwright/test';
import { compareRegion, dynamicMasks, LIMIT, openState, stage, tileStates } from './compare';

test.describe('tiles', () => {
  for (const { name } of tileStates) {
    test(`the stage of ${name} is within 2% of the picture`, async ({ page }) => {
      await openState(page, name);
      const share = await compareRegion(page, name, stage, await dynamicMasks(page), 'tiles');
      console.log(`tiles ${name}: ${(share * 100).toFixed(3)} %`);
      expect(share).toBeLessThanOrEqual(LIMIT);
    });
  }

  test('two video calls show one tile each and the focus call has the star', async ({ page }) => {
    await openState(page, 'two-calls');
    await expect(page.getByTestId('call-tile')).toHaveCount(2);
    await expect(page.getByTestId('focus-star')).toHaveCount(1);
    await expect(page.getByTestId('call-tile').first().getByTestId('focus-star')).toBeVisible();
  });

  test('four calls show the Merge calls button, a Resume button for the held call and avatars for held and audio tiles', async ({ page }) => {
    await openState(page, 'merged');
    const stageView = page.getByTestId('stage');
    await expect(stageView.getByText('Merge calls', { exact: true })).toBeVisible();
    await expect(stageView.getByText('Resume', { exact: true })).toHaveCount(1);
    await expect(page.getByTestId('call-tile')).toHaveCount(4);
    await expect(page.getByTestId('tile-avatar')).toHaveCount(2);
  });
});
