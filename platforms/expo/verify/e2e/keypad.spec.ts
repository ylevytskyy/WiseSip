import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';
import { logDir } from './compare';

const CALL = 'accounts=1001:test1001&theme=dark&lang=en&script=wait=2,call=1003,wait-calls=1';

test('the Keypad button of a running call opens the keypad, whose keys send tones', async ({ page }) => {
  await page.goto('/?' + CALL);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  const stage = page.getByTestId('stage');
  await stage.getByRole('button', { name: 'Keypad' }).click();
  const panel = stage.getByTestId('keypad-panel');
  await expect(panel).toBeVisible();
  await expect(stage.getByRole('button', { name: 'Keypad' })).toHaveAttribute('aria-expanded', 'true');
  await expect(panel).toContainText('Send tones');
  for (const key of ['1', '2', '#']) await panel.getByRole('button', { name: key, exact: true }).click();
  await expect(panel).toContainText('12#');
  await expect(page.getByText('sent the tone #')).toBeVisible();
  mkdirSync(logDir, { recursive: true });
  await page.screenshot({ path: join(logDir, 'keypad-open.png') });
  await stage.getByRole('button', { name: 'Keypad' }).click();
  await expect(panel).toBeHidden();
});
