// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/ChatListTests.swift (case names kept).
// The clock, time zone and locale are injected: every test runs at 10 Dec 2026, 15:00 UTC, in the UTC zone.
import en from '../../l10n/en';
import uk from '../../l10n/uk';
import { ChatList, type NewChatRefusal, newChatRefusalKey } from '../chatList';
import { MemoryChatStore } from '../memoryStore';
import { newMessage } from '../models';

const date = (year: number, month: number, day: number, hour = 12, minute = 0): number =>
  Date.UTC(year, month - 1, day, hour, minute);

const now = date(2026, 12, 10, 15, 0);

/** The app's own word for "Yesterday", read from the shipped Chats table, so the test fails if the table lacks it. */
const yesterdayWord: Record<string, string> = { en: en['list.yesterday'], uk: uk['list.yesterday'] };

function list(store: MemoryChatStore, locale = 'en-US'): ChatList {
  return new ChatList(store, { now: () => now, timeZone: 'UTC', locale, yesterday: yesterdayWord[locale.slice(0, 2)] });
}

interface Msg {
  text: string;
  at: number;
  system?: boolean;
}

function addChat(store: MemoryChatStore, peer: string, at: number, messages: Msg[], user = '1211', unread = 0): void {
  const chat = store.addChat({ accountUser: user, peer, lastActivity: at, unread });
  for (const m of messages) {
    store.addMessage(chat.id, newMessage({ outgoing: false, text: m.text, date: m.at, state: 'sent', isSystem: m.system ?? false }));
  }
}

describe('ChatList', () => {
  it('rowsShowATimeYesterdayAndADateTheNewestTextAndTheBadge', () => {
    const store = new MemoryChatStore();
    addChat(store, 'today', date(2026, 12, 10, 9, 5), [
      { text: 'older', at: date(2026, 12, 10, 8, 0) },
      { text: 'newest text', at: date(2026, 12, 10, 9, 5) },
      { text: 'system row', at: date(2026, 12, 10, 9, 6), system: true },
    ], '1211', 3);
    addChat(store, 'yesterday', date(2026, 12, 9, 23, 30), [{ text: 'y', at: date(2026, 12, 9, 23, 30) }]);
    addChat(store, 'old', date(2025, 3, 4, 10, 0), [{ text: 'o', at: date(2025, 3, 4, 10, 0) }]);

    const rows = list(store).rows('');
    expect(rows.map((r) => r.peer)).toEqual(['today', 'yesterday', 'old']);
    expect(rows[0].time).toBe('9:05 AM');
    expect(rows[1].time).toBe('Yesterday');
    expect(rows[2].time).toBe('3/4/25');
    expect(rows[0].lastMessage).toBe('newest text');
    expect(rows[0].badge).toBe(3);
    expect(rows[1].badge).toBeNull();
    expect(rows[0].target).toEqual({ user: '1211', peer: 'today' });
  });

  it('yesterdayReadsVchoraInUkrainian', () => {
    const store = new MemoryChatStore();
    addChat(store, 'y', date(2026, 12, 9, 23, 30), [{ text: 'y', at: date(2026, 12, 9, 23, 30) }]);
    addChat(store, 't', date(2026, 12, 10, 9, 5), [{ text: 't', at: date(2026, 12, 10, 9, 5) }]);
    expect(list(store, 'uk-UA').rows('').map((r) => r.time)).toEqual(['09:05', 'Вчора']);
  });

  it('aChatWithoutMessagesHasAnEmptyLastMessage', () => {
    const store = new MemoryChatStore();
    addChat(store, 'empty', date(2026, 12, 10, 9, 5), []);
    expect(list(store).rows('')[0]?.lastMessage).toBe('');
  });

  it('searchRowsAreTheStoreResultsInOrderAndClearingRestoresAll', () => {
    const store = new MemoryChatStore();
    addChat(store, 'alice', date(2026, 12, 1), [{ text: 'lunch', at: date(2026, 12, 1) }]);
    addChat(store, 'bob', date(2026, 12, 3), [{ text: 'hello', at: date(2026, 12, 3) }]);
    addChat(store, 'carol', date(2026, 12, 2), [{ text: 'hello again', at: date(2026, 12, 2) }]);
    const chats = list(store);
    expect(chats.rows('HELLO').map((r) => r.peer)).toEqual(['bob', 'carol']);
    expect(chats.rows('').map((r) => r.peer)).toEqual(['bob', 'carol', 'alice']);
  });

  it.each(['1212', 'sip:1212@127.0.0.1', ' 1212 ', 'SIP:1212', '1212@127.0.0.1'])(
    'aTargetIsAcceptedAndNormalised (%j)',
    (input) => {
      expect(list(new MemoryChatStore()).resolve(input, '1211')).toEqual({
        ok: true,
        value: { kind: 'new', target: { user: '1211', peer: '1212' } },
      });
    },
  );

  it.each<[string, NewChatRefusal]>([
    ['', 'empty'],
    ['   ', 'empty'],
    ['12 12', 'hasSpaces'],
    ['sip:', 'empty'],
    ['sip:@host', 'empty'],
  ])('aBadTargetIsRefusedWithAReason (%j)', (input, reason) => {
    expect(list(new MemoryChatStore()).resolve(input, '1211')).toEqual({ ok: false, reason });
  });

  it('anExistingChatOpensInsteadOfANewOne', () => {
    const store = new MemoryChatStore();
    addChat(store, '1212', date(2026, 12, 1), [{ text: 'hi', at: date(2026, 12, 1) }]);
    addChat(store, '1213', date(2026, 12, 1), [], '1214');
    const chats = list(store);
    expect(chats.resolve('sip:1212@127.0.0.1', '1211')).toEqual({
      ok: true,
      value: { kind: 'existing', target: { user: '1211', peer: '1212' } },
    });
    // The same peer under another account is a different chat.
    expect(chats.resolve('1213', '1211')).toEqual({
      ok: true,
      value: { kind: 'new', target: { user: '1211', peer: '1213' } },
    });
  });

  it('everyRefusalHasAKeyInTheChatsTable', () => {
    for (const reason of ['empty', 'hasSpaces'] as const) {
      const key = newChatRefusalKey(reason);
      expect(key.startsWith('newchat.error.')).toBe(true);
      expect(en[key]).toBeDefined();
      expect(uk[key]).toBeDefined();
    }
  });
});
