import { expect, test } from '@playwright/test';

const ONE = 'accounts=1001:test1001&theme=dark&lang=en&script=wait=2';

test.use({ permissions: ['clipboard-read', 'clipboard-write'] });

test('Copy puts the events on the clipboard and Clear empties the log', async ({ page }) => {
  await page.goto('/?' + ONE);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  await page.getByLabel('Copy the events').click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toMatch(/^\d\d:\d\d:\d\d WiseSipDemo started\n/);
  await expect(page.getByTestId('events-count')).not.toHaveText('0');
  await page.getByLabel('Clear the events').click();
  await expect(page.getByTestId('events-count')).toHaveText('0');
  await expect(page.getByText('WiseSipDemo started')).toHaveCount(0);
});
