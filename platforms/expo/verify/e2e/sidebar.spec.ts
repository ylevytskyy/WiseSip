import { expect, test } from '@playwright/test';
import { compareRegion, LIMIT, lookStates, openState, sidebar } from './compare';

test.describe('sidebar', () => {
  for (const { name, theme, lang } of lookStates) {
    test(`the sidebar of ${name} is within 2% of the picture`, async ({ page }) => {
      await openState(page, name, { theme, lang });
      const share = await compareRegion(page, name, sidebar, [], 'sidebar');
      console.log(`sidebar ${name}: ${(share * 100).toFixed(3)} %`);
      expect(share).toBeLessThanOrEqual(LIMIT);
    });
  }

  test('the account card always lists the accounts under an Accounts title', async ({ page }) => {
    await openState(page, 'idle');
    const card = page.getByTestId('sidebar');
    await expect(card.getByText('Accounts', { exact: true })).toBeVisible();
    await expect(card.getByText('1001@127.0.0.1', { exact: true })).toBeVisible();
    await expect(card.getByText('1001 · UDP', { exact: true })).toBeVisible();
  });

  test('a second account adds the Call from picker', async ({ page }) => {
    await openState(page, 'accounts-main');
    const side = page.getByTestId('sidebar');
    await expect(side.getByText('Call from', { exact: true })).toBeVisible();
    await expect(side.getByText('1003@127.0.0.1', { exact: true })).toBeVisible();
  });
});
