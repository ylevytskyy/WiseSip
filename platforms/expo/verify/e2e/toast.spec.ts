import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test } from '@playwright/test';
import { logDir } from './compare';

// Two calls merged, then the first held: the phone refuses to hold a merged leg, and the stage tells it in a toast.
const REFUSED_HOLD = 'accounts=1001:test1001,1002:test1002&theme=dark&lang=en'
  + '&script=wait=2,call-from=1001:1003,call-from=1002:1004,wait-calls=2,merge,wait=1,hold=1001';

test('a refused hold shows a toast over the stage', async ({ page }) => {
  await page.goto('/?' + REFUSED_HOLD);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  const toast = page.getByTestId('stage').getByTestId('toast');
  await expect(toast).toBeVisible();
  await expect(toast).toContainText('The hold or resume was refused (merged)');
  mkdirSync(logDir, { recursive: true });
  await page.screenshot({ path: join(logDir, 'toast-refused-hold.png') });
  // The model takes it away after 4 s.
  await expect(toast).toBeHidden({ timeout: 6_000 });
});
