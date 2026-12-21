// The Expo Messenger's Settings and account editor on its web build (slice 4.2; specs/expo-messenger-sample/spec.md
// stories 14-16): the account row, the editor's defaults, the port that follows the transport, the UDP warning, each
// validation message in the Swift order, a new account that registers, Remove deleting the account's chats and calls,
// and the appearance choice. Pictures go to .logs/expo-messenger/shots/web-<size>-<scheme>-<screen>.png.
import { expect, type Page, test } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

const SHOTS = process.env.MESSENGER_SHOTS_DIR ?? resolve(__dirname, '../../../../../.logs/expo-messenger/shots');
mkdirSync(SHOTS, { recursive: true });

const ME = '1211';
const SIZES = { phone: { width: 390, height: 844 }, wide: { width: 1180, height: 760 } } as const;

async function launch(page: Page, query = ''): Promise<void> {
  const registered = page.waitForEvent('console', { predicate: (m) => m.text() === `MESSENGER registered ${ME}` });
  await page.goto(`/?seed&account=${ME}:test${ME}@sim.test:5061${query}`);
  await registered;
  await expect(page.getByTestId('chat-row-1212')).toBeVisible();
}

async function shot(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: join(SHOTS, `web-${name}.png`) });
}

async function openSection(page: Page, section: 'chats' | 'calls' | 'settings', wide: boolean): Promise<void> {
  await page.getByTestId(`${wide ? 'sidebar' : 'tab'}-${section}`).click();
}

for (const [size, viewport] of Object.entries(SIZES)) {
  for (const scheme of ['light', 'dark'] as const) {
    test(`${size} ${scheme}: the account row, the editor's defaults, the UDP warning and each validation message`, async ({ page }) => {
      await page.setViewportSize(viewport);
      await launch(page, `&appearance=${scheme}`);
      const name = `${size}-${scheme}`;
      await openSection(page, 'settings', size === 'wide');

      // The row: the user (no profile name), address and transport, the status word, Registers, Edit, Remove.
      const row = page.getByTestId(`account-row-${ME}`);
      await expect(row).toContainText(ME);
      await expect(row.getByTestId('account-address')).toHaveText(`${ME}@sim.test:5061 · TLS`);
      await expect(row.getByTestId('account-status')).toHaveText('Registered');
      await expect(row.getByTestId('account-edit')).toHaveText('Edit');
      await expect(row.getByTestId('account-remove')).toHaveText('Remove');
      await expect(page.getByTestId('settings-add-account')).toContainText('Add account');
      for (const choice of ['System', 'Light', 'Dark']) await expect(page.getByTestId('settings')).toContainText(choice);
      await shot(page, `${name}-settings`);

      // A new account: TLS on 5061, registering.
      await page.getByTestId('settings-add-account').click();
      const editor = page.getByTestId('account-editor');
      await expect(editor).toContainText('New account');
      await expect(editor.getByTestId('editor-port')).toHaveValue('5061');
      await expect(editor.getByTestId('editor-transport-tls')).toHaveAttribute('aria-checked', 'true');
      await expect(editor.getByTestId('editor-udp-warning')).toHaveCount(0);
      await expect(editor).toContainText('CA certificate');
      await expect(editor).toContainText('Choose file…');

      // Validation in the Swift order: user, domain, port, password, then a user that exists.
      const error = editor.getByTestId('editor-error');
      await editor.getByTestId('editor-save').click();
      await expect(error).toHaveText('Enter a user.');
      await editor.getByTestId('editor-user').fill('1300');
      await editor.getByTestId('editor-save').click();
      await expect(error).toHaveText('Enter a domain.');
      await editor.getByTestId('editor-domain').fill('sim.test');
      await editor.getByTestId('editor-port').fill('70000');
      await editor.getByTestId('editor-save').click();
      await expect(error).toHaveText('The port must be from 1 to 65535.');
      await editor.getByTestId('editor-port').fill('5061');
      await editor.getByTestId('editor-save').click();
      await expect(error).toHaveText('Enter a password.');
      await editor.getByTestId('editor-password').fill('test1300');
      await editor.getByTestId('editor-user').fill(ME);
      await editor.getByTestId('editor-save').click();
      await expect(error).toHaveText('An account with this user already exists.');
      await editor.getByTestId('editor-user').fill('1300');

      // UDP: the default port follows and the warning shows; back to TLS, both go back.
      await editor.getByTestId('editor-transport-udp').click();
      await expect(editor.getByTestId('editor-port')).toHaveValue('5060');
      await expect(editor.getByTestId('editor-udp-warning')).toContainText('UDP is not recommended for chat.');
      await shot(page, `${name}-account-editor`);
      await editor.getByTestId('editor-transport-tls').click();
      await expect(editor.getByTestId('editor-port')).toHaveValue('5061');
      await expect(editor.getByTestId('editor-udp-warning')).toHaveCount(0);
      await editor.getByTestId('editor-cancel').click();
      await expect(page.getByTestId('account-editor')).toHaveCount(0);
      await expect(page.getByTestId('account-row-1300')).toHaveCount(0);
    });
  }
}

test.describe('phone, light', () => {
  test.use({ viewport: SIZES.phone, colorScheme: 'light' });

  test('a saved account is listed with its transport and registers', async ({ page }) => {
    await launch(page);
    await openSection(page, 'settings', false);
    await page.getByTestId('settings-add-account').click();
    const editor = page.getByTestId('account-editor');
    await editor.getByTestId('editor-user').fill('1300');
    await editor.getByTestId('editor-password').fill('test1300');
    await editor.getByTestId('editor-domain').fill('sim.test');
    await editor.getByTestId('editor-profile-name').fill('Desk');
    await editor.getByTestId('editor-transport-tcp').click();
    await editor.getByTestId('editor-save').click();
    await expect(page.getByTestId('account-editor')).toHaveCount(0);
    const row = page.getByTestId('account-row-1300');
    await expect(row).toContainText('Desk');
    await expect(row.getByTestId('account-address')).toHaveText('1300@sim.test:5060 · TCP');
    await expect(row.getByTestId('account-status')).toHaveText('Registered');
  });

  test('editing locks the user, and Registers off stops the account', async ({ page }) => {
    await launch(page);
    await openSection(page, 'settings', false);
    const row = page.getByTestId(`account-row-${ME}`);
    await row.getByTestId('account-edit').click();
    const editor = page.getByTestId('account-editor');
    await expect(editor).toContainText('Edit account');
    await expect(editor.getByTestId('editor-user')).toHaveValue(ME);
    await expect(editor.getByTestId('editor-user')).not.toBeEditable();
    await expect(editor.getByTestId('editor-port')).toHaveValue('5061');
    await editor.getByTestId('editor-cancel').click();
    await row.getByTestId('account-registers').click();
    await expect(row.getByTestId('account-status')).toHaveText('Stopped');
  });

  test('Remove deletes the account, its chats and its calls', async ({ page }) => {
    await launch(page);
    await openSection(page, 'settings', false);
    await page.getByTestId(`account-row-${ME}`).getByTestId('account-remove').click();
    await expect(page.getByTestId(`account-row-${ME}`)).toHaveCount(0);
    await openSection(page, 'chats', false);
    await expect(page.locator('[data-testid^="chat-row-"]')).toHaveCount(0);
    await expect(page.getByText('No chats yet')).toBeVisible();
    await openSection(page, 'calls', false);
    await expect(page.getByTestId('call-history-empty')).toContainText('No calls yet');
    await shot(page, 'phone-light-call-history-empty');
  });

  test('Dark turns the app dark and System follows the browser again', async ({ page }) => {
    await launch(page);
    await openSection(page, 'settings', false);
    const settings = page.getByTestId('settings');
    await expect(settings).toHaveCSS('background-color', 'rgb(242, 242, 247)');
    await page.getByTestId('appearance-dark').click();
    await expect(page.getByTestId('appearance-dark')).toHaveAttribute('aria-checked', 'true');
    await expect(settings).toHaveCSS('background-color', 'rgb(0, 0, 0)');
    await page.getByTestId('appearance-system').click();
    await expect(settings).toHaveCSS('background-color', 'rgb(242, 242, 247)');
  });
});
