import { expect, test } from '@playwright/test';

const ONE = 'accounts=1001:test1001&theme=dark&lang=en&script=wait=2';

test('the number line takes typing, a SIP address too, and Return calls', async ({ page }) => {
  await page.goto('/?' + ONE);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  const field = page.getByLabel('Number or SIP address');
  await field.fill('alice@example.com');
  await expect(field).toHaveValue('alice@example.com');
  await field.fill('');
  await field.pressSequentially('1003');
  await field.press('Enter');
  await expect(page.getByText('1001: calling 1003 (video)')).toBeVisible();
});
