import { expect, test, type Page } from '@playwright/test';

const URL = '/?accounts=1001:test1001&theme=dark&lang=en&script=wait=3,call=1003,wait-calls=1,wait=2';
const sizes = [
  { width: 390, height: 844 },
  { width: 320, height: 640 },
];

async function box(locator: ReturnType<Page['getByTestId']>) {
  const b = await locator.boundingBox();
  expect(b).not.toBeNull();
  return b!;
}

test.describe('the top bar over a call', () => {
  for (const { width, height } of sizes) {
    test(`the call capsule never overlaps the pane toggles at ${width}x${height}`, async ({ page }) => {
      await page.setViewportSize({ width, height });
      await page.goto(URL);
      await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
      const stage = page.getByTestId('stage');
      await expect(stage.getByTestId('call-clock').first()).toBeVisible();
      const capsule = await box(stage.getByTestId('call-header'));
      const toggles = [await box(page.getByRole('button', { name: 'Dialer' })), await box(page.getByRole('button', { name: 'Statistics and events' }))];
      for (const toggle of toggles) {
        const apart = capsule.x + capsule.width <= toggle.x || toggle.x + toggle.width <= capsule.x || capsule.y + capsule.height <= toggle.y || toggle.y + toggle.height <= capsule.y;
        expect(apart, `capsule ${JSON.stringify(capsule)} vs toggle ${JSON.stringify(toggle)}`).toBe(true);
      }
    });
  }
});
