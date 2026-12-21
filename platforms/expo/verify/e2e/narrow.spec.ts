import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { expect, test, type Page } from '@playwright/test';
import { logDir } from './compare';

const URL = '/?accounts=1001:test1001&theme=dark&lang=en';
const sizes = [
  { width: 1024, height: 768, wide: true },
  { width: 768, height: 1024, wide: false },
  { width: 390, height: 844, wide: false },
];

async function open(page: Page, width: number, height: number) {
  await page.setViewportSize({ width, height });
  await page.goto(URL);
  await expect(page.getByTestId('stage').getByText('Ready to call', { exact: true })).toBeVisible();
}

async function shot(page: Page, width: number, height: number, state: string) {
  mkdirSync(logDir, { recursive: true });
  await page.waitForTimeout(350); // the panel slide is 180 ms
  await page.screenshot({ path: join(logDir, `narrow-${width}x${height}-${state}.png` ) });
}

const box = async (page: Page, id: string) => (await page.getByTestId(id).boundingBox())!;

for (const { width, height, wide } of sizes) {
  test.describe(`${width}x${height}`, () => {
    if (wide) {
      test('shows the three panes', async ({ page }) => {
        await open(page, width, height);
        await expect(page.getByTestId('sidebar')).toBeVisible();
        await expect(page.getByTestId('inspector')).toBeVisible();
        expect((await box(page, 'sidebar')).width).toBe(272);
        expect((await box(page, 'inspector')).width).toBe(288);
        await expect(page.getByTestId('panel-scrim')).toHaveCount(0);
        await shot(page, width, height, 'panes');
      });
      return;
    }

    test('shows the stage only', async ({ page }) => {
      await open(page, width, height);
      await expect(page.getByTestId('sidebar')).toHaveCount(0);
      await expect(page.getByTestId('inspector')).toHaveCount(0);
      expect((await box(page, 'stage')).width).toBe(width);
      await shot(page, width, height, 'stage');
    });

    test('opens the sidebar from the left and closes it', async ({ page }) => {
      await open(page, width, height);
      await page.getByRole('button', { name: 'Dialer' }).click();
      await expect(page.getByTestId('sidebar')).toBeVisible();
      await expect(page.getByTestId('inspector')).toHaveCount(0);
      await page.waitForTimeout(350);
      const b = await box(page, 'panel-sidebar');
      // Up to 440 pt the panel is the whole window; wider narrow windows keep the 272 sheet and its scrim.
      expect([b.x, b.width]).toEqual([0, width <= 440 ? width : 272]);
      await shot(page, width, height, 'sidebar');
      if (b.width < width) {
        await page.mouse.click(width - 5, height / 2);
      } else {
        await page.getByRole('button', { name: 'Dialer' }).click();
      }
      await expect(page.getByTestId('sidebar')).toHaveCount(0);
      await expect(page.getByTestId('panel-scrim')).toHaveCount(0);
    });

    test('opens the inspector from the right and closes it by Escape', async ({ page }) => {
      await open(page, width, height);
      await page.getByRole('button', { name: 'Statistics and events' }).click();
      await expect(page.getByTestId('inspector')).toBeVisible();
      await expect(page.getByTestId('sidebar')).toHaveCount(0);
      await page.waitForTimeout(350);
      const b = await box(page, 'panel-inspector');
      expect([b.x + b.width, b.width]).toEqual([width, width <= 440 ? width : 288]);
      await shot(page, width, height, 'inspector');
      await page.keyboard.press('Escape');
      await expect(page.getByTestId('inspector')).toHaveCount(0);
    });

    test('the open inspector leaves the two top buttons clear: the sidebar button swaps the panel', async ({ page }) => {
      await open(page, width, height);
      await page.getByRole('button', { name: 'Statistics and events' }).click();
      await expect(page.getByTestId('inspector')).toBeVisible();
      await page.getByRole('button', { name: 'Dialer' }).click();
      await expect(page.getByTestId('sidebar')).toBeVisible();
      await expect(page.getByTestId('inspector')).toHaveCount(0);
    });

    test('closes the open panel when the window grows past 1000 pt', async ({ page }) => {
      await open(page, width, height);
      await page.getByRole('button', { name: 'Dialer' }).click();
      await expect(page.getByTestId('panel-scrim')).toBeVisible();
      await page.setViewportSize({ width: 1180, height: 760 });
      await expect(page.getByTestId('panel-scrim')).toHaveCount(0);
      await expect(page.getByTestId('sidebar')).toBeVisible();
      await expect(page.getByTestId('inspector')).toBeVisible();
      await page.setViewportSize({ width, height });
      await expect(page.getByTestId('panel-scrim')).toHaveCount(0);
      await expect(page.getByTestId('sidebar')).toHaveCount(0);
    });

    if (width === 390) {
      test('dials a number and starts a call from the sidebar panel', async ({ page }) => {
        await open(page, width, height);
        await page.getByRole('button', { name: 'Dialer' }).click();
        const sidebar = page.getByTestId('sidebar');
        for (const key of '1003') await page.getByLabel(key, { exact: true }).click();
        await expect(sidebar.getByLabel('Number or SIP address')).toHaveValue('1003');
        await shot(page, width, height, 'dialed');
        await sidebar.getByText('Video', { exact: true }).click();
        const stage = page.getByTestId('stage');
        await expect(page.getByTestId('sidebar')).toHaveCount(0);
        await expect(stage.getByText('1003', { exact: true }).first()).toBeVisible();
        await expect(stage.getByTestId('call-clock').first()).toBeVisible();
        await shot(page, width, height, 'call');
        await stage.getByRole('button', { name: 'End' }).last().click();
        await expect(stage.getByText('Ready to call', { exact: true })).toBeVisible();
      });
    }
  });
}
