import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test, type Locator, type Page } from '@playwright/test';
import { logDir } from './compare';

const ONE = 'accounts=1001:test1001&theme=dark&lang=en';
const CALL = ONE + '&script=wait=3,call=1003,wait-calls=1,wait=2';

async function open(page: Page, width: number, height: number, query: string) {
  await page.setViewportSize({ width, height });
  await page.goto('/?' + query);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
}

async function shot(page: Page, width: number, height: number, state: string) {
  mkdirSync(logDir, { recursive: true });
  await page.waitForTimeout(350);
  await page.screenshot({ path: join(logDir, `polish-${width}x${height}-${state}.png`) });
}

/** Every box of the locator lies inside the viewport, inside the safe area, and inside the container when one is given. */
async function expectInside(items: Locator, width: number, height: number, inset = { top: 0, right: 0, bottom: 0, left: 0 }, within?: Locator) {
  const count = await items.count();
  expect(count).toBeGreaterThan(0);
  const outer = within ? (await within.boundingBox())! : { x: inset.left, y: inset.top, width: width - inset.left - inset.right, height: height - inset.top - inset.bottom };
  for (let i = 0; i < count; i++) {
    const b = (await items.nth(i).boundingBox())!;
    expect(b, 'item ' + i + ' is drawn').not.toBeNull();
    expect(b.x, 'left of ' + i).toBeGreaterThanOrEqual(outer.x - 0.5);
    expect(b.y, 'top of ' + i).toBeGreaterThanOrEqual(outer.y - 0.5);
    expect(b.x + b.width, 'right of ' + i).toBeLessThanOrEqual(outer.x + outer.width + 0.5);
    expect(b.y + b.height, 'bottom of ' + i).toBeLessThanOrEqual(outer.y + outer.height + 0.5);
  }
}

for (const [width, height] of [[390, 844], [320, 640]] as const) {
  test.describe(`phone ${width}x${height}`, () => {
    test('a single call has no card; the header and the control bar are not clipped', async ({ page }) => {
      await open(page, width, height, CALL);
      const stage = page.getByTestId('stage');
      // One call: the pill, the hero and the control bar already carry it — the card list only draws for two or more.
      await expect(stage.getByTestId('call-row')).toHaveCount(0);
      const header = stage.getByTestId('call-header');
      await expect(header).toBeVisible();
      await expectInside(header, width, height);
      const bar = stage.getByTestId('control-bar');
      await expectInside(bar, width, height);
      await expectInside(bar.getByRole('button'), width, height, undefined, bar);
      await shot(page, width, height, 'call');
    });

    test('the idle chips wrap inside the window', async ({ page }) => {
      await open(page, width, height, ONE + '&script=wait=1');
      const chips = page.getByTestId('idle-chips');
      await expect(chips).toBeVisible();
      await expectInside(chips, width, height);
      await expectInside(chips.getByText(/UDP|H\.264|G\.711|DTMF|Hold/), width, height, undefined, chips);
      await shot(page, width, height, 'idle');
    });
  });
}

test.describe('phone 390x844 with a panel open', () => {
  test('the two top buttons work over an open inspector without force', async ({ page }) => {
    await open(page, 390, 844, ONE + '&script=wait=1');
    await page.getByRole('button', { name: 'Statistics and events' }).click();
    await expect(page.getByTestId('inspector')).toBeVisible();
    await page.waitForTimeout(350);
    await shot(page, 390, 844, 'inspector');
    const toggle = page.getByRole('button', { name: 'Statistics and events' });
    const b = (await toggle.boundingBox())!;
    const hit = await page.evaluate(([x, y]) => document.elementFromPoint(x, y)?.closest('[aria-label]')?.getAttribute('aria-label'), [b.x + b.width / 2, b.y + b.height / 2]);
    expect(hit).toBe('Statistics and events');
    // The other button swaps the panel, the same button closes it.
    await page.getByRole('button', { name: 'Dialer' }).click();
    await expect(page.getByTestId('sidebar')).toBeVisible();
    await expect(page.getByTestId('inspector')).toHaveCount(0);
    await page.waitForTimeout(350);
    await shot(page, 390, 844, 'sidebar');
    await page.getByRole('button', { name: 'Dialer' }).click();
    await expect(page.getByTestId('sidebar')).toHaveCount(0);
    await expect(page.getByTestId('panel-scrim')).toHaveCount(0);
  });

  test('the sidebar panel leaves the top buttons clear and the inspector button closes the swapped panel', async ({ page }) => {
    await open(page, 390, 844, ONE + '&script=wait=1');
    await page.getByRole('button', { name: 'Dialer' }).click();
    await expect(page.getByTestId('sidebar')).toBeVisible();
    await page.getByRole('button', { name: 'Statistics and events' }).click();
    await expect(page.getByTestId('inspector')).toBeVisible();
    await expect(page.getByTestId('sidebar')).toHaveCount(0);
  });
});

test.describe('safe areas (insets=top,right,bottom,left, as a notch phone reports)', () => {
  const inset = { top: 47, right: 0, bottom: 34, left: 0 };
  test('the top bar and the control bar stay inside them', async ({ page }) => {
    await open(page, 390, 844, CALL + '&insets=47,0,34,0');
    const stage = page.getByTestId('stage');
    await expectInside(stage.getByRole('button', { name: 'Dialer' }), 390, 844, inset);
    await expectInside(stage.getByRole('button', { name: 'Statistics and events' }), 390, 844, inset);
    await expectInside(stage.getByTestId('call-header'), 390, 844, inset);
    await expectInside(stage.getByTestId('control-bar'), 390, 844, inset);
    await shot(page, 390, 844, 'insets-call');
  });

  test('an open panel keeps its content out from under the home indicator and the buttons clear', async ({ page }) => {
    await open(page, 390, 844, ONE + '&script=wait=1&insets=47,0,34,0');
    await page.getByRole('button', { name: 'Dialer' }).click();
    await page.waitForTimeout(350);
    const panel = (await page.getByTestId('panel-sidebar').boundingBox())!;
    expect(panel.y).toBeGreaterThanOrEqual(47 + 28);
    expect(panel.y + panel.height).toBe(844);
    await shot(page, 390, 844, 'insets-sidebar');
    await page.getByRole('button', { name: 'Statistics and events' }).click();
    await expect(page.getByTestId('inspector')).toBeVisible();
  });
});
