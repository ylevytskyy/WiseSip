import { expect, test } from '@playwright/test';
import { compareRegion, dynamicMasks, EDITOR_PROFILES, editorStates, LIMIT, openState, sheet } from './compare';

const alone = { x: 0, y: 0, width: sheet.width, height: sheet.height };

test.describe('account editor look', () => {
  for (const name of editorStates) {
    test(`the sheet of ${name} is within 2% of the picture`, async ({ page }) => {
      await openState(page, name, { lang: name.endsWith('uk') ? 'uk' : 'en' });
      const masks = await dynamicMasks(page);
      // The dots of a password field are the browser's, not macOS's: the field's inside is left out of the count.
      const box = await page.getByTestId('editor-password').boundingBox();
      if (box) masks.push({ x: Math.floor(box.x), y: Math.floor(box.y), width: Math.ceil(box.width), height: Math.ceil(box.height) });
      const share = await compareRegion(page, name, sheet, masks, 'sheet', alone);
      console.log(`sheet ${name}: ${(share * 100).toFixed(3)} %`);
      expect(share).toBeLessThanOrEqual(LIMIT);
    });
  }
});

const open = async (page: import('@playwright/test').Page, extra = '') => {
  await page.goto('/?profiles=' + encodeURIComponent(EDITOR_PROFILES) + extra);
  await page.getByTestId('shell').waitFor();
};

test.describe('account editor behaviour', () => {
  test('the "..." button of the account card opens the sheet on the first profile, and Done closes it', async ({ page }) => {
    await open(page);
    const card = page.getByTestId('sidebar');
    await expect(card.getByText('Alice (1171)', { exact: true }).first()).toBeVisible();
    await card.getByRole('button', { name: 'Account', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Manage Accounts…' }).click();
    const sheetView = page.getByTestId('account-editor-sheet');
    await expect(sheetView.getByText('SIP Accounts', { exact: true })).toBeVisible();
    await expect(sheetView.getByText('Edit Account', { exact: true })).toBeVisible();
    await expect(sheetView.getByLabel('User', { exact: true })).toHaveValue('1171');
    await expect(sheetView.getByLabel('Password', { exact: true })).toHaveValue('test1171');
    await sheetView.getByRole('button', { name: 'Done', exact: true }).last().click();
    await expect(page.getByTestId('account-editor')).toBeHidden();
  });

  test('the register switch of Spare registers it, and switching it off unregisters it', async ({ page }) => {
    await open(page, '&editor=1');
    const spare = page.getByTestId('editor-row-1173');
    await expect(spare.getByText('Online')).toBeHidden();
    await spare.getByRole('switch').click();
    await expect(spare.getByText('Online', { exact: true })).toBeVisible();
    await spare.getByRole('switch').click();
    await expect(spare.getByText('Online')).toBeHidden();
    await expect(page.getByTestId('editor-row-1171').getByText('Online', { exact: true })).toBeVisible();
  });

  test('a new account with nothing filled in shows the three error texts', async ({ page }) => {
    await open(page, '&editor=1');
    const sheetView = page.getByTestId('account-editor-sheet');
    await sheetView.getByRole('button', { name: 'Add Account' }).click();
    await expect(sheetView.getByText('New Account', { exact: true })).toBeVisible();
    await sheetView.getByLabel('Port', { exact: true }).fill('70000');
    await sheetView.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(sheetView.getByText('User is required.', { exact: true })).toBeVisible();
    await expect(sheetView.getByText('Server domain is required.', { exact: true })).toBeVisible();
    await expect(sheetView.getByText('Port must be a number between 1 and 65535.', { exact: true })).toBeVisible();
  });

  test('a new account is saved into the list, and deleted after the confirmation', async ({ page }) => {
    await open(page, '&editor=1');
    const sheetView = page.getByTestId('account-editor-sheet');
    await sheetView.getByRole('button', { name: 'Add Account' }).click();
    await sheetView.getByLabel('Label', { exact: true }).fill('Desk');
    await sheetView.getByLabel('User', { exact: true }).fill('1180');
    await sheetView.getByLabel('Domain / Server', { exact: true }).fill('127.0.0.1');
    await sheetView.getByRole('radio', { name: 'TCP', exact: true }).click();
    await sheetView.getByRole('button', { name: 'Save', exact: true }).click();
    const row = page.getByTestId('editor-row-1180');
    await expect(row.getByText('Desk', { exact: true })).toBeVisible();
    await expect(row.getByText('1180@127.0.0.1:5060 · TCP', { exact: true })).toBeVisible();
    await expect(sheetView.getByText('Edit Account', { exact: true })).toBeVisible();

    await sheetView.getByRole('button', { name: 'Delete Account' }).click();
    await expect(page.getByText('Remove "Desk" and its saved password from Keychain?', { exact: true })).toBeVisible();
    await page.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(row).toBeVisible();
    await sheetView.getByRole('button', { name: 'Delete Account' }).click();
    await page.getByTestId('delete-confirm').getByRole('button', { name: 'Delete', exact: true }).click();
    await expect(row).toBeHidden();
  });

  test('saving a switched-on profile reads Save & Register and registers it again', async ({ page }) => {
    await open(page, '&editor=1');
    const sheetView = page.getByTestId('account-editor-sheet');
    await expect(sheetView.getByRole('button', { name: 'Save & Register', exact: true })).toBeVisible();
    await sheetView.getByLabel('Label', { exact: true }).fill('Alice renamed');
    await sheetView.getByRole('button', { name: 'Save & Register', exact: true }).click();
    await expect(page.getByTestId('editor-row-1171').getByText('Alice renamed', { exact: true })).toBeVisible();
    await expect(page.getByTestId('editor-row-1171').getByText('Online', { exact: true })).toBeVisible();
    await page.getByTestId('editor-row-1173').getByRole('button', { name: 'Spare (1173)' }).click();
    await expect(sheetView.getByRole('button', { name: 'Save', exact: true })).toBeVisible();
  });
});
