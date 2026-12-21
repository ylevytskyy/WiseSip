// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/ContactNameTests.swift (case names kept).
// Deferred (need code of later slices): theSeededContactsHaveTheirNames (DemoSeed, 3.7), aStoreFromBeforeNamesOpensWithItsChats (the SQLite store's upgrade, 2.2).
import { ChatList } from '../chatList';
import { ChatService } from '../chatService';
import { MemoryChatStore } from '../memoryStore';
import { callTitle, type CallRecord, type Chat, chatTitle } from '../models';
import { FakeChatBackend } from './fakes/fakeChatBackend';

const chatOf = (accountUser: string, peer: string, name: string | null = null): Chat => ({
  id: 0, accountUser, peer, lastActivity: 0, unread: 0, name,
});

describe('ContactName', () => {
  it('aContactIsShownByItsNameAndWithoutOneByItsNumber', () => {
    const chat = chatOf('1211', '1213');
    expect(chatTitle(chat)).toBe('1213');
    chat.name = 'Sam';
    expect(chatTitle(chat)).toBe('Sam');
    chat.name = '  ';
    expect(chatTitle(chat)).toBe('1213');
  });

  it('aNameIsKeptTrimmedForItsAccountOnlyAndABlankOneClearsIt', () => {
    const store = new MemoryChatStore();
    store.addChat({ accountUser: '1211', peer: '1213' });
    store.addChat({ accountUser: '1214', peer: '1213' });
    const service = new ChatService(new FakeChatBackend(), store);
    service.setName(' Sam \n', '1211', '1213');
    expect(store.name('1211', '1213')).toBe('Sam');
    expect(store.name('1214', '1213')).toBeNull();
    service.setName('   ', '1211', '1213');
    expect(store.name('1211', '1213')).toBeNull();
    expect(store.chats('')).toHaveLength(2);
  });

  it('namingAPeerWithoutAChatMakesOneAndABlankNameMakesNone', () => {
    const store = new MemoryChatStore();
    const service = new ChatService(new FakeChatBackend(), store);
    service.setName(' ', '1211', '1213');
    expect(store.chats('')).toHaveLength(0);
    service.setName('Sam', '1211', '1213');
    expect(store.name('1211', '1213')).toBe('Sam');
    expect(store.chats('')).toHaveLength(1);
  });

  it('theChatListShowsTheNameAndFindsItByNameAndByNumber', () => {
    const store = new MemoryChatStore();
    store.addChat({ accountUser: '1211', peer: '1213', lastActivity: 200_000, name: 'Sam' });
    store.addChat({ accountUser: '1211', peer: '1214', lastActivity: 100_000 });
    const list = new ChatList(store, { now: () => 300_000, timeZone: 'UTC', locale: 'en-US' });
    expect(list.rows('').map((r) => r.title)).toEqual(['Sam', '1214']);
    expect(list.rows('sAM').map((r) => r.peer)).toEqual(['1213']);
    expect(list.rows('1213').map((r) => r.title)).toEqual(['Sam']);
  });

  it('theCallLogNamesAPeerByTheChatOfTheSameAccount', () => {
    const sam = chatOf('1211', '1213', 'Sam');
    const plain = chatOf('1211', '1214');
    const record = (accountUser: string, peer: string): CallRecord => ({
      id: 0, accountUser, peer, directionRaw: 'incoming', video: false, start: 0, duration: 1,
    });
    const records = [record('1211', '1213'), record('1211', '1214'), record('1212', '1213'), record('1211', '1299')];
    expect(records.map((r) => callTitle(r, [sam, plain]))).toEqual(['Sam', '1214', '1213', '1299']);
  });
});
