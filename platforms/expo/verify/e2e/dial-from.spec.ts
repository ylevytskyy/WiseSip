import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';
import { logDir } from './compare';

const TWO = 'accounts=1001:test1001,1002:test1002&theme=dark&lang=en&script=wait=3';

test('Call from picks the account the next call goes out from', async ({ page }) => {
  await page.goto('/?' + TWO);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  await page.getByRole('button', { name: 'Call from' }).click();
  const list = page.getByTestId('dial-from-list');
  await expect(list).toBeVisible();
  mkdirSync(logDir, { recursive: true });
  await page.screenshot({ path: join(logDir, 'dial-from-open.png') });
  await list.getByRole('button', { name: '1002@127.0.0.1' }).click();
  await expect(list).toBeHidden();
  await expect(page.getByRole('button', { name: 'Call from' })).toContainText('1002@127.0.0.1');
  for (const key of ['1', '0', '0', '4']) await page.getByRole('button', { name: key, exact: true }).first().click();
  const video = page.getByTestId('sidebar').getByText('Video', { exact: true });
  await video.click();
  await expect(page.getByText('1002: calling 1004 (video)')).toBeVisible();
});
