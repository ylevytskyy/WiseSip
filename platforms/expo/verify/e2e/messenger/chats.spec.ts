// The Expo Messenger's chat screens on its web build (slice 4.1; specs/expo-messenger-sample/spec.md stories 4-10): the
// chat list, a conversation, the contact info and the key-change banner, seeded at 390x844 and 1180x760, light and dark.
// The far end is the web build's simulated phone, reached through window.wisesipMessenger.phone (automation builds only).
// Pictures go to .logs/expo-messenger/shots/web-<size>-<scheme>-<screen>.png.
import { expect, type Page, test } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

const SHOTS = process.env.MESSENGER_SHOTS_DIR ?? resolve(__dirname, '../../../../../.logs/expo-messenger/shots');
mkdirSync(SHOTS, { recursive: true });

const ME = '1211';
const SIZES = { phone: { width: 390, height: 844 }, wide: { width: 1180, height: 760 } } as const;
const SAFETY_NUMBER = /^(\d{5} ){11}\d{5}$/;

type Far = 'receiveText' | 'rekey';

/** Plays the far end on the simulated phone. */
async function far(page: Page, action: Far, ...args: string[]): Promise<void> {
  await page.evaluate(
    ([name, rest]) => {
      const phone = (window as unknown as { wisesipMessenger: { phone: Record<string, (...a: string[]) => void> } }).wisesipMessenger.phone;
      phone[name as string](...(rest as string[]));
    },
    [action, args] as const,
  );
}

/** Starts seeded with the account 1211; returns once it registered (the runner's line), so the far end reaches it. */
async function launch(page: Page, query = ''): Promise<void> {
  const registered = page.waitForEvent('console', { predicate: (m) => m.text() === `MESSENGER registered ${ME}` });
  await page.goto(`/?seed&account=${ME}:test${ME}@sim.test:5061${query}`);
  await registered;
  await expect(page.getByTestId('chat-row-1212')).toBeVisible();
}

async function shot(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: join(SHOTS, `web-${name}.png`) });
}

const row = (page: Page, peer: string) => page.getByTestId(`chat-row-${peer}`);
const message = (page: Page, text: string) => page.locator('[data-testid^="bubble-"]').filter({ hasText: text });

for (const [size, viewport] of Object.entries(SIZES)) {
  for (const scheme of ['light', 'dark'] as const) {
    test(`${size} ${scheme}: chat list, conversation, key-change banner and contact info show their texts and marks`, async ({ page }) => {
      await page.setViewportSize(viewport);
      await launch(page, `&appearance=${scheme}`);
      const name = `${size}-${scheme}`;

      // Chat list: names from the seed, newest first, the newest text, the time words, the unread badge.
      await expect(page.getByText('Chats', { exact: true }).first()).toBeVisible();
      await expect(page.getByPlaceholder('Search chats')).toBeVisible();
      const rows = page.locator('[data-testid^="chat-row-"]');
      await expect(rows).toHaveCount(3);
      await expect(rows.nth(0)).toContainText('Alex');
      await expect(rows.nth(0)).toContainText('Great, I will book a table.');
      await expect(rows.nth(1)).toContainText('Sam');
      await expect(rows.nth(1)).toContainText('Did you get the last one?');
      await expect(rows.nth(1)).toContainText('Yesterday');
      await expect(rows.nth(2)).toContainText('Robin');
      await expect(rows.nth(2)).toContainText('Perfect.');
      await expect(page.getByTestId('badge-1212')).toHaveText('2');
      await expect(page.getByTestId('badge-1213')).toHaveCount(0);
      if (size === 'wide') {
        await expect(page.getByTestId('sidebar')).toBeVisible();
        await expect(page.getByText('The conversation opens here')).toBeVisible();
      } else {
        await expect(page.getByTestId('tab-bar')).toBeVisible();
      }
      await shot(page, `${name}-chat-list`);

      // Conversation: title, the encrypted note, a day separator, both sides, the delivered mark; opening read the chat.
      await row(page, '1212').click();
      const conversation = page.getByTestId('conversation');
      await expect(conversation.getByTestId('conv-title')).toHaveText('Alex');
      await expect(conversation.getByTestId('conv-note')).toHaveText('End-to-end encrypted');
      await expect(conversation.getByTestId('day-separator').first()).toBeVisible();
      await expect(message(page, 'Hi! Are we still on for lunch?')).toBeVisible();
      await expect(message(page, 'Yes, see you at noon, Alex.').getByTestId('mark-twoTicks')).toBeVisible();
      await expect(message(page, 'Great, I will book a table.')).toBeVisible();
      await expect(conversation.getByTestId('mark-twoTicks')).toHaveCount(1);
      await expect(page.getByTestId('composer-send')).toBeDisabled();
      if (size === 'wide') await expect(page.getByTestId('badge-1212')).toHaveCount(0);
      await shot(page, `${name}-conversation`);

      // The peer writes, then comes back with a new key: one banner with the safety number, Accept and Reject.
      await far(page, 'receiveText', '1212', ME, 'Back home now.');
      await expect(message(page, 'Back home now.')).toBeVisible();
      await far(page, 'rekey', '1212');
      await far(page, 'receiveText', '1212', ME, 'New phone, same Alex.');
      const banner = page.getByTestId('key-change-banner');
      await expect(banner).toHaveCount(1);
      await expect(banner).toContainText("This contact's security key changed");
      await expect(banner).toContainText('Safety number');
      await expect(banner.getByTestId('key-change-number')).toHaveText(SAFETY_NUMBER);
      await expect(banner.getByTestId('key-change-accept')).toHaveText('Accept');
      await expect(banner.getByTestId('key-change-reject')).toHaveText('Reject');
      await shot(page, `${name}-key-change`);

      // Contact info: the peer, the name the seed gave, the safety number of the pending key.
      await page.getByTestId('conv-info').click();
      const contact = page.getByTestId('contact-info');
      await expect(contact).toContainText('Contact');
      await expect(contact.getByTestId('contact-peer')).toHaveText('1212');
      await expect(contact.getByTestId('contact-name')).toHaveValue('Alex');
      await expect(contact).toContainText('Shown instead of the number. Only you see it.');
      await expect(contact.getByTestId('contact-safety-number')).toHaveText(SAFETY_NUMBER);
      await expect(contact.getByTestId('contact-safety-number')).toHaveText(await banner.getByTestId('key-change-number').innerText());
      await shot(page, `${name}-contact`);
      await page.getByTestId('contact-done').click();
      await expect(page.getByTestId('contact-info')).toHaveCount(0);

      // Accepting takes the banner away.
      await page.getByTestId('key-change-accept').click();
      await expect(page.getByTestId('key-change-banner')).toHaveCount(0);
    });
  }
}

test.describe('phone, light', () => {
  test.use({ viewport: SIZES.phone, colorScheme: 'light' });

  test('a text to a simulated peer goes sending, sent, then delivered', async ({ page }) => {
    await launch(page);
    await row(page, '1213').click();
    await page.getByTestId('composer-field').fill('See you on Friday');
    await expect(page.getByTestId('composer-send')).toBeEnabled();
    await page.getByTestId('composer-field').press('Enter'); // Return sends on the web
    const sent = message(page, 'See you on Friday');
    await expect(sent.getByTestId('mark-clock')).toBeVisible();
    await expect(page.getByTestId('composer-field')).toHaveValue('');
    await expect(sent.getByTestId('mark-twoTicks')).toBeVisible();
    await expect(sent.getByTestId('mark-clock')).toHaveCount(0);
    await shot(page, 'phone-light-sent');
  });

  test('Shift-Return adds a line instead of sending', async ({ page }) => {
    await launch(page);
    await row(page, '1213').click();
    const field = page.getByTestId('composer-field');
    await field.fill('one');
    await field.press('Shift+Enter');
    await field.pressSequentially('two');
    await expect(field).toHaveValue('one\ntwo');
    await expect(page.locator('[data-testid^="bubble-"]').filter({ hasText: 'two' })).toHaveCount(0);
  });

  test('a send while a key change waits fails with its reason; after Accept, Retry delivers it', async ({ page }) => {
    await launch(page);
    await row(page, '1214').click();
    await far(page, 'receiveText', '1214', ME, 'Hello from Robin');
    await expect(message(page, 'Hello from Robin')).toBeVisible();
    await far(page, 'rekey', '1214');
    await far(page, 'receiveText', '1214', ME, 'Robin again');
    await expect(page.getByTestId('key-change-banner')).toBeVisible();
    await page.getByTestId('composer-field').fill('Is this really you?');
    await page.getByTestId('composer-send').click();
    const held = message(page, 'Is this really you?');
    await expect(held.getByTestId('mark-warning')).toBeVisible();
    await expect(held.getByTestId('message-failure')).toHaveText("The contact's key changed. Decide first.");
    await shot(page, 'phone-light-send-failed');
    await page.getByTestId('key-change-accept').click();
    await expect(page.getByTestId('key-change-banner')).toHaveCount(0);
    await held.getByTestId('message-retry').click();
    await expect(held.getByTestId('mark-twoTicks')).toBeVisible();
    await expect(held.getByTestId('message-failure')).toHaveCount(0);
  });

  test('a plain incoming text is marked Not encrypted and changes the note', async ({ page }) => {
    await launch(page);
    await row(page, '1212').click();
    await page.evaluate(() => {
      const phone = (window as unknown as { wisesipMessenger: { phone: { receiveText: (...a: unknown[]) => void } } }).wisesipMessenger.phone;
      phone.receiveText('1212', '1211', 'sent in the clear', { encrypted: false });
    });
    await expect(message(page, 'sent in the clear').getByTestId('unencrypted-mark')).toContainText('Not encrypted');
    await expect(page.getByTestId('conv-note')).toHaveText('Not all messages are encrypted');
  });

  test('search matches names and texts, case-insensitive, and says when nothing matches', async ({ page }) => {
    await launch(page);
    const search = page.getByTestId('chat-search');
    await search.fill('LUNCH');
    await expect(page.locator('[data-testid^="chat-row-"]')).toHaveCount(1);
    await expect(row(page, '1212')).toBeVisible();
    await search.fill('robin');
    await expect(page.locator('[data-testid^="chat-row-"]')).toHaveCount(1);
    await expect(row(page, '1214')).toBeVisible();
    await search.fill('zzz');
    await expect(page.locator('[data-testid^="chat-row-"]')).toHaveCount(0);
    await expect(page.getByText('No chats match your search')).toBeVisible();
  });

  test('new chat refuses an empty or spaced number and opens a SIP address as its user part', async ({ page }) => {
    await launch(page);
    await page.getByTestId('new-chat').click();
    const sheet = page.getByTestId('new-chat-sheet');
    await expect(sheet).toContainText('New chat');
    await expect(sheet.getByTestId('new-chat-account-1211')).toHaveCount(0); // one account: no choice
    await sheet.getByTestId('new-chat-start').click();
    await expect(sheet.getByTestId('new-chat-refusal')).toHaveText('Enter a number or a SIP address');
    await sheet.getByTestId('new-chat-peer').fill('12 13');
    await sheet.getByTestId('new-chat-start').click();
    await expect(sheet.getByTestId('new-chat-refusal')).toHaveText('A number or address has no spaces');
    await sheet.getByTestId('new-chat-peer').fill('sip:1300@sim.test');
    await sheet.getByTestId('new-chat-peer').press('Enter');
    await expect(page.getByTestId('new-chat-sheet')).toHaveCount(0);
    await expect(page.getByTestId('conv-title')).toHaveText('1300');
    await expect(page.getByTestId('conv-note')).toHaveText('End-to-end encrypted');
    // The chat appears with its first message.
    await page.getByTestId('composer-field').fill('Hi 1300');
    await page.getByTestId('composer-send').click();
    await expect(message(page, 'Hi 1300').getByTestId('mark-twoTicks')).toBeVisible();
    await page.getByTestId('conv-back').click();
    await expect(page.locator('[data-testid^="chat-row-"]').first()).toContainText('Hi 1300');
  });

  test('a name typed in contact info replaces the number in the list, and a blank one clears it', async ({ page }) => {
    await launch(page);
    await page.getByTestId('new-chat').click();
    await page.getByTestId('new-chat-peer').fill('1400');
    await page.getByTestId('new-chat-start').click();
    await page.getByTestId('composer-field').fill('hello');
    await page.getByTestId('composer-send').click();
    await page.getByTestId('conv-info').click();
    await expect(page.getByTestId('contact-no-number')).toHaveText(
      'No safety number yet. It appears after the first encrypted message.',
    );
    await page.getByTestId('contact-name').fill('  Kim  ');
    await page.getByTestId('contact-done').click(); // saved on leaving
    await expect(page.getByTestId('conv-title')).toHaveText('Kim');
    await page.getByTestId('conv-info').click();
    await page.getByTestId('contact-name').fill(' ');
    await page.getByTestId('contact-name').press('Enter'); // saved on submit
    await page.getByTestId('contact-done').click();
    await expect(page.getByTestId('conv-title')).toHaveText('1400');
  });

  test('in Ukrainian the list says Вчора and the note is translated', async ({ page }) => {
    await launch(page, '&lang=uk');
    await expect(row(page, '1213')).toContainText('Вчора');
    await row(page, '1212').click();
    await expect(page.getByTestId('conv-note')).toHaveText('Наскрізне шифрування');
  });
});
