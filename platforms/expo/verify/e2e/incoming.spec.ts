import { expect, test } from '@playwright/test';
import { compareRegion, dynamicMasks, LIMIT, openState, stage, type Region } from './compare';

// The overlay's own column; the panes under it are checked by the stage, sidebar and inspector specs.
const column: Region = { x: 420, y: 150, width: 340, height: 470 };
// The pulse rings (240x230 around the 120 px avatar at 590,263) leave the avatar itself in view.
const rings: Region[] = [
  { x: 470, y: 148, width: 240, height: 55 },
  { x: 470, y: 323, width: 240, height: 55 },
  { x: 470, y: 203, width: 60, height: 120 },
  { x: 650, y: 203, width: 60, height: 120 },
];

test.describe('incoming', () => {
  test('a ringing video call shows the caller, the account and three answers over the window', async ({ page }) => {
    await openState(page, 'incoming');
    // The stage under the overlay shows the same call in its row, so look inside the overlay only.
    const overlay = page.getByTestId('incomingoverlay');
    await expect(overlay.getByText('1003', { exact: true })).toBeVisible();
    await expect(overlay.getByText('1003@172.20.0.2', { exact: true })).toBeVisible();
    await expect(overlay.getByText('to 1001@127.0.0.1', { exact: true })).toBeVisible();
    await expect(overlay.getByText('Incoming video call')).toBeVisible();
    for (const name of ['Decline', 'Audio only', 'Answer']) await expect(overlay.getByText(name, { exact: true })).toBeVisible();
  });

  test('the overlay column of the incoming picture matches within 2 %', async ({ page }) => {
    await openState(page, 'incoming');
    const share = await compareRegion(page, 'incoming', column, rings, 'overlay');
    console.log('incoming overlay share', share);
    expect(share).toBeLessThanOrEqual(LIMIT);
  });

  test('the dimmed stage under the overlay matches within 2 %', async ({ page }) => {
    await openState(page, 'incoming');
    const share = await compareRegion(page, 'incoming', stage, [...(await dynamicMasks(page)), ...rings], 'stage');
    console.log('incoming stage share', share);
    expect(share).toBeLessThanOrEqual(LIMIT);
  });

  test('the glass look blurs the panes under the overlay; capture=flat does not', async ({ page }) => {
    await openState(page, 'incoming', { flat: false });
    const filter = (id: string) => page.getByTestId(id).evaluate((el) => getComputedStyle(el).backdropFilter);
    expect(await filter('incomingoverlay')).toContain('blur');
    await openState(page, 'incoming');
    expect(await filter('incomingoverlay')).toBe('none');
  });
});
