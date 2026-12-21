// The Expo Messenger's call screens and call history on its web build (slice 4.2; specs/expo-messenger-sample/spec.md
// stories 11-13): incoming -> answer -> active -> hang up -> ended for 3 s, then closed; the record in the history and
// Call back. The far end is the web build's simulated phone (window.wisesipMessenger.phone, automation builds only).
// Pictures go to .logs/expo-messenger/shots/web-<size>-<scheme>-<screen>.png.
import { expect, type Page, test } from '@playwright/test';
import { mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';

const SHOTS = process.env.MESSENGER_SHOTS_DIR ?? resolve(__dirname, '../../../../../.logs/expo-messenger/shots');
mkdirSync(SHOTS, { recursive: true });

const ME = '1211';
const SIZES = { phone: { width: 390, height: 844 }, wide: { width: 1180, height: 760 } } as const;
/** The demo seed's four call records. */
const SEEDED_RECORDS = 4;

/** Starts seeded with the account 1211 and collects the MESSENGER lines; returns once it registered. */
async function launch(page: Page, query = ''): Promise<string[]> {
  const lines: string[] = [];
  page.on('console', (m) => {
    if (m.text().startsWith('MESSENGER ')) lines.push(m.text());
  });
  const registered = page.waitForEvent('console', { predicate: (m) => m.text() === `MESSENGER registered ${ME}` });
  await page.goto(`/?seed&account=${ME}:test${ME}@sim.test:5061${query}`);
  await registered;
  await expect(page.getByTestId('chat-row-1212')).toBeVisible();
  return lines;
}

/** A simulated peer calls 1211. */
async function ring(page: Page, from: string, video: boolean): Promise<void> {
  const id = await page.evaluate(
    ([peer, me, withVideo]) => {
      const phone = (window as unknown as { wisesipMessenger: { phone: { ring: (...a: unknown[]) => string | null } } }).wisesipMessenger.phone;
      return phone.ring(peer, me, withVideo);
    },
    [from, ME, video] as const,
  );
  expect(id).not.toBeNull();
}

async function shot(page: Page, name: string): Promise<void> {
  await page.screenshot({ path: join(SHOTS, `web-${name}.png`) });
}

async function openCalls(page: Page, size: string): Promise<void> {
  await page.getByTestId(size === 'wide' ? 'sidebar-calls' : 'tab-calls').click();
  await expect(page.getByTestId('call-history')).toBeVisible();
}

/** The rows of the call history (a row holds its title; the title itself does not). */
const records = (page: Page) => page.locator('[data-testid^="call-record-"]').filter({ has: page.getByTestId('call-record-title') });

for (const [size, viewport] of Object.entries(SIZES)) {
  for (const scheme of ['light', 'dark'] as const) {
    test(`${size} ${scheme}: incoming, active, ended for 3 s, then the record in the history`, async ({ page }) => {
      await page.setViewportSize(viewport);
      const lines = await launch(page, `&appearance=${scheme}`);
      const name = `${size}-${scheme}`;

      // Calls: the seeded history first, newest first, missed in red.
      await openCalls(page, size);
      await expect(records(page)).toHaveCount(SEEDED_RECORDS);
      await shot(page, `${name}-call-history-seeded`);

      // Incoming: the caller's name (the seed's), the kind, the three answers; the automation hears the screen.
      await ring(page, '1213', true);
      const incoming = page.getByTestId('incoming-call');
      await expect(incoming).toBeVisible();
      await expect(incoming.getByTestId('call-title')).toHaveText('Sam');
      await expect(incoming.getByTestId('incoming-kind')).toHaveText('Incoming video call');
      await expect(incoming.getByTestId('incoming-answer-video')).toContainText('Answer with video');
      await expect(incoming.getByTestId('incoming-answer')).toContainText('Answer');
      await expect(incoming.getByTestId('incoming-decline')).toContainText('Decline');
      await expect.poll(() => lines).toContain('MESSENGER screen incoming-call');
      await shot(page, `${name}-incoming-call`);

      // Active: the clock, the remote picture and this side's tile (placeholders on the web), the softphone's controls.
      await incoming.getByTestId('incoming-answer-video').click();
      const screen = page.getByTestId('call-screen');
      await expect(screen).toBeVisible();
      await expect(page.getByTestId('incoming-call')).toHaveCount(0);
      await expect(screen.getByTestId('call-title')).toHaveText('Sam');
      await expect(screen.getByTestId('call-status')).toHaveText(/^00:0[1-9]$/);
      await expect(screen.getByTestId('call-remote-video')).toBeVisible();
      await expect(screen.getByTestId('call-preview')).toBeVisible();
      for (const [id, label] of [['call-mute', 'Mute'], ['call-camera', 'Stop video'], ['call-hold', 'Hold'], ['call-keypad-button', 'Keypad'], ['call-end', 'End']])
        await expect(screen.getByTestId(id)).toContainText(label);
      await screen.getByTestId('call-mute').click();
      await expect(screen.getByTestId('call-mute')).toContainText('Unmute');
      await screen.getByTestId('call-hold').click();
      await expect(screen.getByTestId('call-status')).toHaveText('On hold');
      await screen.getByTestId('call-hold').click();
      await expect(screen.getByTestId('call-status')).toHaveText(/^00:\d\d$/);
      await shot(page, `${name}-active-call`);

      // Hang up: the same screen says why, without controls, with Close; it goes by itself after 3 s.
      await screen.getByTestId('call-end').click();
      const ended = page.getByTestId('ended-call');
      await expect(ended).toBeVisible();
      const endedAt = Date.now();
      await expect(screen.getByTestId('call-status')).toHaveText('You ended the call');
      await expect(screen.getByTestId('call-controls')).toHaveCount(0);
      await expect(ended.getByTestId('ended-close')).toContainText('Close');
      await expect.poll(() => lines).toContain('MESSENGER screen ended-call');
      await shot(page, `${name}-ended-call`);
      await expect(page.getByTestId('call-presenter')).toHaveCount(0, { timeout: 6_000 });
      expect(Date.now() - endedAt).toBeGreaterThanOrEqual(2_000);
      await expect.poll(() => lines).toContain('MESSENGER screen ended-call-gone');

      // The record: newest first, named, incoming video with its duration.
      await expect(records(page)).toHaveCount(SEEDED_RECORDS + 1);
      await expect(records(page).first().getByTestId('call-record-title')).toHaveText('Sam');
      await expect(records(page).first().getByTestId('call-record-detail')).toHaveText(/^Incoming · Video · 0:0\d$/);
      await shot(page, `${name}-call-history`);
    });
  }
}

test.describe('phone, light', () => {
  test.use({ viewport: SIZES.phone, colorScheme: 'light' });

  test('Close takes the ended call away at once', async ({ page }) => {
    await launch(page);
    await ring(page, '1212', false);
    await page.getByTestId('incoming-answer').click();
    await expect(page.getByTestId('call-screen')).toBeVisible();
    await page.evaluate(() => (window as unknown as { wisesipMessenger: { phone: { farEndHangUp: () => void } } }).wisesipMessenger.phone.farEndHangUp());
    await expect(page.getByTestId('call-status')).toHaveText('The other side ended the call');
    await page.getByTestId('ended-close').click();
    await expect(page.getByTestId('call-presenter')).toHaveCount(0, { timeout: 1_000 });
  });

  test('a new call replaces the ended screen at once', async ({ page }) => {
    await launch(page);
    await ring(page, '1212', false);
    await page.getByTestId('incoming-answer').click();
    await page.getByTestId('call-end').click();
    await expect(page.getByTestId('ended-call')).toBeVisible();
    await ring(page, '1214', false);
    await expect(page.getByTestId('incoming-call')).toBeVisible({ timeout: 1_000 });
    await expect(page.getByTestId('call-title')).toHaveText('Robin');
  });

  test('a declined call closes at once and is recorded as missed, in red', async ({ page }) => {
    await launch(page);
    await ring(page, '1214', false);
    await page.getByTestId('incoming-decline').click();
    await expect(page.getByTestId('call-presenter')).toHaveCount(0, { timeout: 1_000 });
    await openCalls(page, 'phone');
    const first = records(page).first();
    await expect(first.getByTestId('call-record-title')).toHaveText('Robin');
    await expect(first.getByTestId('call-record-detail')).toHaveText('Missed · Voice');
    await expect(first.getByTestId('call-direction-missed')).toBeVisible();
    await expect(first.getByTestId('call-record-title')).toHaveCSS('color', 'rgb(255, 59, 48)');
  });

  test('Call back dials the peer of the record with its kind, once for a double tap', async ({ page }) => {
    await launch(page);
    await openCalls(page, 'phone');
    const first = records(page).first();
    const peer = await first.getByTestId('call-record-title').innerText();
    const kind = (await first.getByTestId('call-record-detail').innerText()).includes('Video') ? 'Video' : 'Voice';
    const back = first.locator('[data-testid^="call-back-"]');
    await back.dblclick();
    const screen = page.getByTestId('call-screen');
    await expect(screen).toBeVisible();
    await expect(screen.getByTestId('call-title')).toHaveText(peer);
    await expect(screen.getByTestId('call-status')).toHaveText(/^(Calling…|Ringing…|00:\d\d)$/);
    await expect(page.getByTestId('alert')).toHaveCount(0);
    await screen.getByTestId('call-end').click();
    await expect(page.getByTestId('call-presenter')).toHaveCount(0, { timeout: 6_000 });
    await expect(records(page)).toHaveCount(SEEDED_RECORDS + 1);
    await expect(records(page).first().getByTestId('call-record-title')).toHaveText(peer);
    await expect(records(page).first().getByTestId('call-record-detail')).toContainText(`Outgoing · ${kind}`);
  });

  test('the voice call button of a conversation dials once for a double tap', async ({ page }) => {
    await launch(page);
    await page.getByTestId('chat-row-1212').click();
    await page.getByTestId('conv-call-voice').dblclick();
    await expect(page.getByTestId('call-screen')).toBeVisible();
    await expect(page.getByTestId('call-title')).toHaveText('Alex');
    await expect(page.getByTestId('alert')).toHaveCount(0);
  });
});
