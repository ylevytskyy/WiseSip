import { expect, test, type Page } from '@playwright/test';

// Real time and the real model over the simulated phone: it registers in 0.3 s, rings after 0.5 s, answers 1.5 s after that.
test.use({ colorScheme: 'dark' });

async function start(page: Page, account = true) {
  await page.goto(account ? '/?accounts=1001:test1001' : '/');
  await page.getByTestId('shell').waitFor();
  const mac = await page.evaluate(() => /Mac/.test(navigator.platform));
  // The same key as the menu item has: Cmd on a Mac, Ctrl elsewhere; the two pane keys are Ctrl+Alt there.
  const press = (chord: string) => page.keyboard.press(chord.replace('Cmd', mac ? 'Meta' : 'Control'));
  const pane = (letter: string, macChord: string) => page.keyboard.press(mac ? macChord : 'Control+Alt+' + letter);
  return { press, pane };
}

const dial = async (page: Page, digits: string) => {
  for (const key of digits) await page.getByLabel(key, { exact: true }).click();
};
const stage = (page: Page) => page.getByTestId('stage');

test.describe('keyboard commands', () => {
  test('Cmd+D does nothing without a number and calls with video with one', async ({ page }) => {
    const { press } = await start(page);
    await expect(page.getByText('Online', { exact: true }).first()).toBeVisible();
    await press('Cmd+d');
    await expect(page.getByTestId('inspector')).not.toContainText('calling');
    await dial(page, '1003');
    await press('Cmd+d');
    await expect(page.getByTestId('inspector')).toContainText('1001: calling 1003 (video)');
    await expect(page.getByTestId('inspector')).toContainText('1001: ringing at the far end');
    await press('Cmd+.');
    await expect(stage(page).getByText('Ready to call', { exact: true })).toBeVisible();
  });

  test('Cmd+Shift+D starts an audio call', async ({ page }) => {
    const { press } = await start(page);
    await expect(page.getByText('Online', { exact: true }).first()).toBeVisible();
    await dial(page, '1003');
    await press('Cmd+Shift+d');
    await expect(page.getByTestId('inspector')).toContainText('1001: call answered');
    await expect(page.getByTestId('inspector')).toContainText('1001: calling 1003');
    await expect(page.getByTestId('inspector')).not.toContainText('(video)');
  });

  test('Cmd+Shift+M mutes and unmutes, Cmd+Shift+V stops and starts the video, with the menu words', async ({ page }) => {
    const { press } = await start(page);
    await expect(page.getByText('Online', { exact: true }).first()).toBeVisible();
    await dial(page, '1003');
    await press('Cmd+d');
    await expect(stage(page).getByTestId('call-clock').first()).toBeVisible();
    await press('Cmd+Shift+m');
    await expect(stage(page).getByRole('button', { name: 'Unmute' }).first()).toBeVisible();
    await press('Cmd+Shift+m');
    await expect(stage(page).getByRole('button', { name: 'Mute' }).first()).toBeVisible();
    await press('Cmd+Shift+v');
    await expect(stage(page).getByRole('button', { name: 'Start video' }).first()).toBeVisible();
    await press('Cmd+Shift+v');
    await expect(stage(page).getByRole('button', { name: 'Stop video' }).first()).toBeVisible();
  });

  test('Cmd+Shift+H holds and resumes, Cmd+. hangs up', async ({ page }) => {
    const { press } = await start(page);
    await expect(page.getByText('Online', { exact: true }).first()).toBeVisible();
    await dial(page, '1003');
    await press('Cmd+d');
    await expect(stage(page).getByTestId('call-clock').first()).toBeVisible();
    await press('Cmd+Shift+h');
    await expect(stage(page).getByText('On hold', { exact: true }).first()).toBeVisible();
    await press('Cmd+Shift+h');
    await expect(stage(page).getByText('On hold', { exact: true })).toHaveCount(0);
    await press('Cmd+.');
    await expect(stage(page).getByText('Ready to call', { exact: true })).toBeVisible();
  });

  test('Cmd+. cancels a call that still rings; Hold does nothing while it rings', async ({ page }) => {
    const { press } = await start(page);
    await expect(page.getByText('Online', { exact: true }).first()).toBeVisible();
    await dial(page, '1003');
    await press('Cmd+d');
    await expect(page.getByTestId('inspector')).toContainText('1001: ringing at the far end');
    await press('Cmd+Shift+h');
    await expect(page.getByTestId('inspector')).not.toContainText('hold');
    await press('Cmd+.');
    await expect(stage(page).getByText('Ready to call', { exact: true })).toBeVisible();
    await expect(page.getByTestId('inspector')).not.toContainText('hold');
  });

  test('Ctrl+Cmd+S hides and shows the dialer, Opt+Cmd+I the statistics and events', async ({ page }) => {
    const { pane } = await start(page);
    await expect(page.getByTestId('sidebar')).toBeVisible();
    await pane('s', 'Control+Meta+s');
    await expect(page.getByTestId('sidebar')).toHaveCount(0);
    await pane('s', 'Control+Meta+s');
    await expect(page.getByTestId('sidebar')).toBeVisible();
    await expect(page.getByTestId('inspector')).toBeVisible();
    await pane('i', 'Alt+Meta+i');
    await expect(page.getByTestId('inspector')).toHaveCount(0);
    await pane('i', 'Alt+Meta+i');
    await expect(page.getByTestId('inspector')).toBeVisible();
  });

  test('Cmd+, opens the account editor', async ({ page }) => {
    const { press } = await start(page);
    await press('Cmd+,');
    await expect(page.getByTestId('account-editor-sheet')).toBeVisible();
  });

  test('Cmd+Shift+G merges two calls when the board can', async ({ page }) => {
    await page.goto('/?accounts=1001:test1001,1003:test1003&script=wait=1,call-from=1001:1005,call-from=1003:1005,wait-calls=2');
    await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
    const mac = await page.evaluate(() => /Mac/.test(navigator.platform));
    const before = await page.getByRole('button', { name: 'Split' }).count();
    await page.keyboard.press(mac ? 'Meta+Shift+g' : 'Control+Shift+g');
    await expect(page.getByRole('button', { name: 'Split' }).first()).toBeVisible();
    expect(before).toBe(0);
  });
});
