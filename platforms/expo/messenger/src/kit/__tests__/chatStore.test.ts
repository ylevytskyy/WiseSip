// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/ChatStoreTests.swift (case names kept).
import { DatabaseSync } from 'node:sqlite';

import { MemoryChatStore } from '../memoryStore';
import { type ChatStore, deliveryState, newMessage } from '../models';
import { SqliteChatStore, type SqlDatabase, type SqlValue } from '../store.native';

type Make = () => ChatStore;

/** expo-sqlite's synchronous calls over Node's SQLite, so the SQL of SqliteChatStore runs in Jest. */
function nodeDatabase(path = ':memory:'): SqlDatabase {
  const db = new DatabaseSync(path);
  return {
    execSync: (sql) => db.exec(sql),
    runSync: (sql, params: SqlValue[]) => {
      const result = db.prepare(sql).run(...params);
      return { lastInsertRowId: Number(result.lastInsertRowid), changes: Number(result.changes) };
    },
    getAllSync: <T>(sql: string, params: SqlValue[]) => db.prepare(sql).all(...params) as T[],
  };
}

const stores: [string, Make][] = [
  ['MemoryChatStore', () => new MemoryChatStore()],
  ['SqliteChatStore', () => new SqliteChatStore(nodeDatabase())],
];

const message = (text: string) => newMessage({ outgoing: true, text, date: 0, state: 'sent' });

function seed(store: ChatStore): void {
  const chats: [string, number, string][] = [
    ['alice', 100, 'hello there'],
    ['Bobby', 300, 'Lunch at NOON?'],
    ['carol', 200, 'hello again'],
  ];
  for (const [peer, seconds, text] of chats) {
    const chat = store.addChat({ accountUser: '1211', peer, lastActivity: seconds * 1000 });
    store.addMessage(chat.id, message(text));
  }
}

describe.each(stores)('ChatStore (%s)', (_name, make) => {
  it('emptySearchReturnsAllNewestActivityFirst', () => {
    const store = make();
    seed(store);
    expect(store.chats('').map((c) => c.peer)).toEqual(['Bobby', 'carol', 'alice']);
    expect(store.chats('  \n').map((c) => c.peer)).toEqual(['Bobby', 'carol', 'alice']);
  });

  it('searchMatchesPeerCaseInsensitively', () => {
    const store = make();
    seed(store);
    expect(store.chats('bOB').map((c) => c.peer)).toEqual(['Bobby']);
  });

  it('searchMatchesMessageTextNewestFirst', () => {
    const store = make();
    seed(store);
    expect(store.chats('HELLO').map((c) => c.peer)).toEqual(['carol', 'alice']);
    expect(store.chats('noon').map((c) => c.peer)).toEqual(['Bobby']);
    expect(store.chats('nothing matches')).toEqual([]);
  });

  it('callsAreNewestFirst', () => {
    const store = make();
    (['incoming', 'outgoing', 'missed'] as const).forEach((direction, index) => {
      store.addCall({ accountUser: '1211', peer: `p${index}`, direction, video: false, start: index * 10_000, duration: 5 });
    });
    const calls = store.calls();
    expect(calls.map((c) => c.peer)).toEqual(['p2', 'p1', 'p0']);
    expect(calls.map((c) => c.directionRaw)).toEqual(['missed', 'outgoing', 'incoming']);
  });

  it('enumsAreStoredAsRawStringsWithTypedAccessors', () => {
    const store = make();
    const chat = store.addChat({ accountUser: '1211', peer: 'alice', lastActivity: 0 });
    const m = store.addMessage(chat.id, message('x'));
    expect(m.stateRaw).toBe('sent');
    store.updateMessage({ ...m, stateRaw: 'delivered' });
    expect(store.messages(chat.id)[0].stateRaw).toBe('delivered');
    store.updateMessage({ ...m, stateRaw: 'bogus' });
    // An unknown raw value reads as failed, never as delivered.
    expect(deliveryState(store.messages(chat.id)[0])).toBe('failed');
  });
});

// Beyond the Swift cases: the writes the Swift app makes through SwiftData, which this store spells out.
const profile = (user: string, domain = 'pbx.test') => ({
  user,
  domain,
  port: 5061,
  transportRaw: 'tls',
  caFileName: null,
  registers: true,
  profileName: '',
});

describe.each(stores)('ChatStore writes (%s)', (_name, make) => {
  it('saving a profile of a known user replaces it in place, and deleting removes it', () => {
    const store = make();
    store.saveProfile(profile('1221'));
    store.saveProfile(profile('1222'));
    store.saveProfile({ ...profile('1221', 'other.test'), registers: false, caFileName: 'ca.pem' });
    expect(store.profiles()).toEqual([
      { ...profile('1221', 'other.test'), registers: false, caFileName: 'ca.pem' },
      profile('1222'),
    ]);
    store.deleteProfile('1221');
    expect(store.profiles().map((p) => p.user)).toEqual(['1222']);
  });

  it('a chat is found by account and peer, and its name is the one written last', () => {
    const store = make();
    const chat = store.addChat({ accountUser: '1221', peer: '1212', lastActivity: 5 });
    expect(store.name('1221', '1212')).toBeNull();
    store.updateChat({ ...chat, name: 'Alex', unread: 2 });
    expect(store.chat('1221', '1212')).toEqual({ ...chat, name: 'Alex', unread: 2 });
    expect(store.name('1221', '1212')).toBe('Alex');
    expect(store.chat('1222', '1212')).toBeNull();
  });

  it('search matches the name the user gave, in any script', () => {
    const store = make();
    const chat = store.addChat({ accountUser: '1221', peer: '1212', lastActivity: 5 });
    store.updateChat({ ...chat, name: 'Олена' });
    store.addMessage(chat.id, message('Привіт'));
    expect(store.chats('олЕНА').map((c) => c.peer)).toEqual(['1212']);
    expect(store.chats('ПРИВІТ').map((c) => c.peer)).toEqual(['1212']);
  });

  it('messages come back oldest first with every field', () => {
    const store = make();
    const chat = store.addChat({ accountUser: '1221', peer: '1212', lastActivity: 0 });
    const later = newMessage({ outgoing: false, text: 'b', date: 20, state: 'delivered', encrypted: false });
    const earlier = {
      ...newMessage({ outgoing: true, text: 'a', date: 10, state: 'failed', coreID: 'p1/7', failureReason: 'timeout' }),
      isSystem: true,
      repeatCount: 3,
    };
    store.addMessage(chat.id, later);
    store.addMessage(chat.id, earlier);
    expect(store.messages(chat.id).map(({ id: _id, chatId, ...rest }) => ({ chatId, ...rest }))).toEqual([
      { chatId: chat.id, ...earlier },
      { chatId: chat.id, ...later },
    ]);
  });

  it("deleting an account's chats and calls leaves the other account's", () => {
    const store = make();
    const mine = store.addChat({ accountUser: '1221', peer: '1212', lastActivity: 0 });
    const theirs = store.addChat({ accountUser: '1222', peer: '1212', lastActivity: 0 });
    store.addMessage(mine.id, message('gone'));
    store.addMessage(theirs.id, message('kept'));
    for (const accountUser of ['1221', '1222']) {
      store.addCall({ accountUser, peer: '1212', direction: 'incoming', video: true, start: 1, duration: 2 });
    }
    store.deleteChats('1221');
    store.deleteCalls('1221');
    expect(store.chats('').map((c) => c.accountUser)).toEqual(['1222']);
    expect(store.messages(mine.id)).toEqual([]);
    expect(store.messages(theirs.id).map((m) => m.text)).toEqual(['kept']);
    expect(store.calls().map((c) => [c.accountUser, c.video])).toEqual([['1222', true]]);
  });
});

describe('SqliteChatStore', () => {
  it('keeps profiles, chats, messages and calls across a reopen of the same file', () => {
    const { mkdtempSync } = jest.requireActual<typeof import('node:fs')>('node:fs');
    const { join } = jest.requireActual<typeof import('node:path')>('node:path');
    const { tmpdir } = jest.requireActual<typeof import('node:os')>('node:os');
    const file = join(mkdtempSync(join(tmpdir(), 'messenger-store-')), 'messenger.db');
    const first = new SqliteChatStore(nodeDatabase(file));
    first.saveProfile(profile('1221'));
    const chat = first.addChat({ accountUser: '1221', peer: '1212', lastActivity: 9 });
    first.addMessage(chat.id, message('hello'));
    first.addCall({ accountUser: '1221', peer: '1212', direction: 'missed', video: false, start: 3, duration: 0 });

    const again = new SqliteChatStore(nodeDatabase(file));
    expect(again.profiles()).toEqual([profile('1221')]);
    expect(again.chats('')).toEqual([chat]);
    expect(again.messages(chat.id).map((m) => m.text)).toEqual(['hello']);
    expect(again.calls().map((c) => c.directionRaw)).toEqual(['missed']);
  });
});
