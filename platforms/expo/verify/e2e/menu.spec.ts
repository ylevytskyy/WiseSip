import { expect, test, type Page } from '@playwright/test';
import { compareRegion, dynamicMasks, LIMIT, logDir, type Region } from './compare';

const window: Region = { x: 0, y: 0, width: 1180, height: 760 };
const LAUNCH = 'accounts=1001:test1001&script=wait=3&clock=2026-01-01T07:05:13&capture=flat';

// The address gives no theme and no language here: what the menu chose, and what was kept, decides.
async function openPlain(page: Page, extra = ''): Promise<void> {
  await page.goto('/?' + LAUNCH + extra);
  await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
  await page.evaluate(() => document.fonts.ready);
}

const shell = (page: Page) => page.getByTestId('shell');

async function openMenu(page: Page) {
  await page.getByTestId('sidebar').getByRole('button', { name: 'Account', exact: true }).click();
  const menu = page.getByRole('menu').first();
  await expect(menu).toBeVisible();
  return menu;
}

async function chooseSub(page: Page, parent: string, item: string) {
  const menu = await openMenu(page);
  await menu.getByRole('menuitem', { name: parent }).click();
  await page.getByRole('menuitemradio', { name: item, exact: true }).click();
  await expect(page.getByRole('menu')).toHaveCount(0);
  await page.mouse.move(600, 700);
  await page.evaluate(() => document.fonts.ready);
}

// The names the menu reads out (the glyphs of check marks and chevrons are decoration).
const names = (items: import('@playwright/test').Locator) => items.evaluateAll((els) => els.map((e) => e.getAttribute('aria-label')));

test.describe('the "..." menu', () => {
  test.use({ colorScheme: 'dark' });

  test('lists Manage Accounts, Appearance, Language and Unregister, and their choices with the Swift titles', async ({ page }) => {
    await openPlain(page);
    const menu = await openMenu(page);
    expect(await names(menu.getByRole('menuitem'))).toEqual(['Manage Accounts…', 'Appearance', 'Language', 'Unregister']);
    await menu.getByRole('menuitem', { name: 'Appearance' }).click();
    expect(await names(page.getByRole('menuitemradio'))).toEqual(['System', 'Light', 'Dark']);
    await expect(page.getByRole('menuitemradio', { name: 'System' })).toHaveAttribute('aria-checked', 'true');
    await menu.getByRole('menuitem', { name: 'Language' }).click();
    expect(await names(page.getByRole('menuitemradio'))).toEqual(['System', 'English', 'Українська', 'Polski']);
    await expect(page.getByRole('menuitemradio', { name: 'System' })).toHaveAttribute('aria-checked', 'true');
    await page.screenshot({ path: logDir + '/menu-language-open.png' }); // for a person to look at
  });

  test('closes on Escape and on a click outside, choosing nothing', async ({ page }) => {
    await openPlain(page);
    await openMenu(page);
    await page.keyboard.press('Escape');
    await expect(page.getByRole('menu')).toHaveCount(0);
    await openMenu(page);
    await page.mouse.click(700, 400);
    await expect(page.getByRole('menu')).toHaveCount(0);
    await expect(shell(page)).toHaveAttribute('data-theme', 'dark');
  });

  test('Manage Accounts opens the account editor', async ({ page }) => {
    await openPlain(page);
    const menu = await openMenu(page);
    await menu.getByRole('menuitem', { name: 'Manage Accounts…' }).click();
    await expect(page.getByTestId('account-editor-sheet')).toBeVisible();
  });

  test('Light, chosen in the menu, draws idle-light within 2% and is kept over a reload', async ({ page }) => {
    await openPlain(page);
    await chooseSub(page, 'Appearance', 'Light');
    await expect(shell(page)).toHaveAttribute('data-theme', 'light');
    const share = await compareRegion(page, 'idle-light', window, await dynamicMasks(page), 'menu-window');
    console.log('menu idle-light window: ' + (share * 100).toFixed(3) + ' %');
    expect(share).toBeLessThanOrEqual(LIMIT);

    await openPlain(page);
    await expect(shell(page)).toHaveAttribute('data-theme', 'light');
    expect(await page.evaluate(() => localStorage.getItem('themeMode'))).toBe('light');
    const again = await compareRegion(page, 'idle-light', window, await dynamicMasks(page), 'menu-window-reload');
    expect(again).toBeLessThanOrEqual(LIMIT);
    const menu = await openMenu(page);
    await menu.getByRole('menuitem', { name: 'Appearance' }).click();
    await expect(page.getByRole('menuitemradio', { name: 'Light' })).toHaveAttribute('aria-checked', 'true');
  });

  test('Українська, chosen in the menu, draws idle-uk within 2% and is kept over a reload', async ({ page }) => {
    await openPlain(page);
    await chooseSub(page, 'Language', 'Українська');
    await expect(shell(page)).toHaveAttribute('data-lang', 'uk');
    const share = await compareRegion(page, 'idle-uk', window, await dynamicMasks(page), 'menu-window');
    console.log('menu idle-uk window: ' + (share * 100).toFixed(3) + ' %');
    expect(share).toBeLessThanOrEqual(LIMIT);

    await page.reload();
    await page.locator('[data-testid="shell"][data-script="done"]').waitFor();
    await expect(shell(page)).toHaveAttribute('data-lang', 'uk');
    expect(await page.evaluate(() => localStorage.getItem('appLanguage'))).toBe('uk');
    expect(await page.evaluate(() => Object.keys(localStorage).sort())).toEqual(['appLanguage']);
  });

  test('System follows the operating system scheme, also when it changes', async ({ page }) => {
    await page.emulateMedia({ colorScheme: 'light' });
    await openPlain(page);
    await expect(shell(page)).toHaveAttribute('data-theme', 'light');
    await page.emulateMedia({ colorScheme: 'dark' });
    await expect(shell(page)).toHaveAttribute('data-theme', 'dark');
  });

  test('a theme or language in the address wins over the kept one', async ({ page }) => {
    await openPlain(page);
    await chooseSub(page, 'Appearance', 'Light');
    await chooseSub(page, 'Language', 'Polski');
    await openPlain(page, '&theme=dark&lang=en');
    await expect(shell(page)).toHaveAttribute('data-theme', 'dark');
    await expect(shell(page)).toHaveAttribute('data-lang', 'en');
    await openPlain(page);
    await expect(shell(page)).toHaveAttribute('data-theme', 'light');
    await expect(shell(page)).toHaveAttribute('data-lang', 'pl');
  });
});
