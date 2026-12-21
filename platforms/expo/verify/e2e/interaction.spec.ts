import { expect, test } from '@playwright/test';

// No script and no clock: the app runs on real time, and a person drives the real PhoneModel over the simulated phone
// (it registers in 0.3 s, rings after 0.5 s and answers 1.5 s after that).
test.describe('buttons in the browser', () => {
  test('type a number, call with Video, hold, then end: the call row, On hold, the idle stage and a Recents entry', async ({ page }) => {
    await page.goto('/?accounts=1001:test1001');
    const sidebar = page.getByTestId('sidebar');
    const stage = page.getByTestId('stage');
    await expect(stage.getByText('Ready to call', { exact: true })).toBeVisible();
    await expect(sidebar.getByText('Calls of this session appear here.')).toBeVisible();

    for (const key of '1003') await page.getByLabel(key, { exact: true }).click();
    await expect(sidebar.getByLabel('Number or SIP address')).toHaveValue('1003');
    await sidebar.getByText('Video', { exact: true }).click();

    // The call row: the far end and its clock, once the far end has answered.
    await expect(stage.getByText('1003', { exact: true }).first()).toBeVisible();
    await expect(stage.getByTestId('call-clock').first()).toBeVisible();

    // The row has its own Hold; the control bar's is the last.
    await stage.getByRole('button', { name: 'Hold' }).last().click();
    await expect(stage.getByText('On hold', { exact: true }).first()).toBeVisible();

    await stage.getByRole('button', { name: 'End' }).last().click();
    await expect(stage.getByText('Ready to call', { exact: true })).toBeVisible();
    await expect(sidebar.getByText('Calls of this session appear here.')).toBeHidden();
    await expect(sidebar.getByRole('button', { name: /1003 .*0:0\d/ })).toHaveCount(1);
  });

  test('with no query the app starts offline with no account, as the macOS demo does without a saved one', async ({ page }) => {
    await page.goto('/');
    await page.getByTestId('shell').waitFor();
    await expect(page.getByTestId('stage').getByText('A video phone on the WiseSip Core', { exact: true })).toBeVisible();
    await expect(page.getByTestId('stage').getByText('Register with a SIP server to make and answer calls.', { exact: true })).toBeVisible();
    await expect(page.getByText('Offline', { exact: true }).first()).toBeVisible();
    await expect(page.getByTestId('inspector')).toContainText('WiseSipDemo started');
  });
});
