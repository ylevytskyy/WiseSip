import { expect, test } from '@playwright/test';
import { existsSync } from 'fs';
import { join } from 'path';
import { compareRegion, logDir, openState, pixel, screenshot, sidebar } from './compare';

function near(actual: number[], expected: number[], tolerance = 2): void {
  actual.forEach((value, i) => expect(Math.abs(value - expected[i])).toBeLessThanOrEqual(tolerance));
}

test.describe('shell', () => {
  test('three panes of 272, flex and 288 with 1 px hairlines in the dark palette', async ({ page }) => {
    await openState(page, 'idle');
    const shot = await screenshot(page);
    // Pixel values: the dark palette of the Swift ThemePalette (panel 0.07/0.075/0.105, stage 0.035/0.04/0.065,
    // hairline white at 9 % over the panel), as 8-bit channels.
    const panel = [18, 19, 27];
    const stage = [9, 10, 17];
    const hairline = [39, 40, 47];
    near(pixel(shot, 270, 400), panel);
    near(pixel(shot, 271, 400), hairline);
    near(pixel(shot, 272, 400), stage);
    near(pixel(shot, 850, 260), stage);
    near(pixel(shot, 891, 400), stage);
    near(pixel(shot, 892, 400), hairline);
    near(pixel(shot, 893, 400), panel);
  });

  test('the light theme and the language come from the address', async ({ page }) => {
    await openState(page, 'idle-uk', { theme: 'light', lang: 'uk' });
    const shot = await screenshot(page);
    near(pixel(shot, 600, 400), [241, 243, 248], 3); // light stage 0.945/0.952/0.972
    await expect(page.getByTestId('shell')).toHaveAttribute('data-lang', 'uk');
  });

  test('the harness writes the diff picture and returns the share of differing pixels', async ({ page }) => {
    await openState(page, 'idle');
    const share = await compareRegion(page, 'idle', sidebar, [], 'sidebar');
    expect(share).toBeGreaterThanOrEqual(0);
    expect(share).toBeLessThanOrEqual(1);
    expect(existsSync(join(logDir, 'idle.sidebar.diff.png'))).toBe(true);
    expect(existsSync(join(logDir, 'idle.sidebar.actual.png'))).toBe(true);
  });
});
