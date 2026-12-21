import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';
import { logDir } from './compare';

const ENDED = 'accounts=1001:test1001&theme=dark&lang=en&script=wait=2,call=1003,wait-calls=1,wait=2,hang-up';

test.use({ permissions: ['clipboard-read', 'clipboard-write'] });

test('after a call the idle stage tells how it went', async ({ page }) => {
  await page.goto('/?' + ENDED);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  const card = page.getByTestId('stage').getByTestId('last-call');
  await expect(card).toBeVisible();
  await expect(card).toContainText('Call ended');
  await expect(card).toContainText('1003');
  await expect(card).toContainText(/Lasted 0:0[1-4]/);
  mkdirSync(logDir, { recursive: true });
  await page.screenshot({ path: join(logDir, 'last-call.png') });
  await card.getByRole('button', { name: 'Report' }).click();
  const report = page.getByTestId('call-report');
  await expect(report).toBeVisible();
  await expect(report).toContainText('Call report');
  await expect(report).toContainText('duration');
  await report.getByRole('button', { name: 'Copy' }).click();
  await expect.poll(() => page.evaluate(() => navigator.clipboard.readText())).toMatch(/^ENDED reason=local-bye duration=/);
  await page.screenshot({ path: join(logDir, 'call-report.png') });
});
