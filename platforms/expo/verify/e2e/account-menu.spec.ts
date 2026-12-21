import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';
import { logDir } from './compare';

const TWO = 'accounts=1001:test1001,1002:test1002&theme=dark&lang=en&script=wait=2';

test('the account menu tells when each account registered, and Unregister takes them offline', async ({ page }) => {
  await page.goto('/?' + TWO);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  await page.getByTestId('sidebar').getByRole('button', { name: 'Account', exact: true }).click();
  const menu = page.getByTestId('account-menu');
  await expect(menu.getByText(/^1001@127\.0\.0\.1: Registered at \d\d:\d\d:\d\d for 59 min$/)).toBeVisible();
  await expect(menu.getByText(/^1002@127\.0\.0\.1: Registered at /)).toBeVisible();
  mkdirSync(logDir, { recursive: true });
  await page.screenshot({ path: join(logDir, 'account-menu.png') });
  await menu.getByRole('menuitem', { name: 'Unregister' }).click();
  await expect(menu).toHaveCount(0);
  await expect(page.getByText('unregistering 1001@127.0.0.1')).toBeVisible();
  await expect(page.getByText('unregistering 1002@127.0.0.1')).toBeVisible();
});
