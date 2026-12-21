// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/DemoSeedTests.swift (case names kept).
import { DemoSeed } from '../demoSeed';
import { callDirection, deliveryState, type ChatStore } from '../models';
import { MemoryChatStore } from '../memoryStore';

/** The only names a seed may show: neutral first names, no brand, no real person. */
const neutralNames = new Set(['Alex', 'Sam', 'Robin', 'Taylor', 'Jordan', 'Casey']);
const now = 1_800_000_000_000;
const hour = 3_600_000;

const chatsOf = (store: ChatStore) => store.chats('');

describe('DemoSeed', () => {
  it('theSeedHasPeers1212To1214', () => {
    expect(DemoSeed.contacts.map((c) => c.peer)).toEqual(['1212', '1213', '1214']);
  });

  it('everyNameComesFromTheNeutralList', () => {
    expect(DemoSeed.contacts.length).toBeGreaterThan(0);
    for (const contact of DemoSeed.contacts) expect(neutralNames.has(contact.name)).toBe(true);
    expect(new Set(DemoSeed.contacts.map((c) => c.name)).size).toBe(DemoSeed.contacts.length);
    expect(DemoSeed.contacts.map((c) => c.name)).toEqual(['Alex', 'Sam', 'Robin']);
  });

  it('eachPeerGetsAChatOfTheUserWithMessagesThatNameThePeer', () => {
    const store = new MemoryChatStore();
    expect(DemoSeed.apply(store, '1211', now)).toBe(true);
    const chats = chatsOf(store);
    expect(new Set(chats.map((c) => c.peer))).toEqual(new Set(['1212', '1213', '1214']));
    for (const chat of chats) {
      const name = DemoSeed.contacts.find((c) => c.peer === chat.peer)!.name;
      const messages = store.messages(chat.id);
      expect(chat.accountUser).toBe('1211');
      expect(chat.name).toBe(name);
      expect(messages.length).toBeGreaterThanOrEqual(3);
      expect(messages.some((m) => m.outgoing) && messages.some((m) => !m.outgoing)).toBe(true);
      expect(messages.some((m) => m.text.includes(name))).toBe(true);
      expect(messages.every((m) => m.date <= now && deliveryState(m) !== 'sending' && !m.isSystem)).toBe(true);
      expect(chat.lastActivity).toBe(Math.max(...messages.map((m) => m.date)));
    }
  });

  it('theChatListShowsAnUnreadBadgeAndAnOlderDay', () => {
    const store = new MemoryChatStore();
    DemoSeed.apply(store, '1211', now);
    const chats = chatsOf(store);
    expect(chats.find((c) => c.peer === '1212')?.unread).toBe(2);
    expect(chats.some((c) => c.unread > 0)).toBe(true);
    expect(chats.some((c) => now - c.lastActivity > 24 * hour)).toBe(true);
    expect(chats.some((c) => now - c.lastActivity < 3 * hour)).toBe(true);
  });

  it('theCallLogHasEveryDirectionAndBothKindsForTheseUsersOnly', () => {
    const store = new MemoryChatStore();
    DemoSeed.apply(store, '1211', now);
    const calls = store.calls();
    expect(calls).toHaveLength(4);
    expect(new Set(calls.map(callDirection))).toEqual(new Set(['incoming', 'outgoing', 'missed']));
    expect(calls.some((c) => c.video) && calls.some((c) => !c.video)).toBe(true);
    expect(calls.every((c) => c.accountUser === '1211' && ['1212', '1213', '1214'].includes(c.peer) && c.start <= now)).toBe(true);
    expect(calls.filter((c) => callDirection(c) === 'missed').every((c) => c.duration === 0)).toBe(true);
  });

  it('aStoreThatHoldsChatsOrCallsIsLeftAlone', () => {
    const store = new MemoryChatStore();
    store.addChat({ accountUser: '1211', peer: '1299' });
    expect(DemoSeed.apply(store, '1211', now)).toBe(false);
    expect(chatsOf(store).map((c) => c.peer)).toEqual(['1299']);
    expect(store.calls()).toEqual([]);

    const onlyCalls = new MemoryChatStore();
    onlyCalls.addCall({ accountUser: '1211', peer: '1299', direction: 'missed', video: false, start: now, duration: 0 });
    expect(DemoSeed.apply(onlyCalls, '1211', now)).toBe(false);
    expect(chatsOf(onlyCalls)).toEqual([]);

    const again = new MemoryChatStore();
    expect(DemoSeed.apply(again, '1211', now)).toBe(true);
    expect(DemoSeed.apply(again, '1211', now)).toBe(false);
    expect(chatsOf(again)).toHaveLength(3);
  });
});
