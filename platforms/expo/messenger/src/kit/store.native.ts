// The ChatStore on iOS and Android: SQLite through expo-sqlite (the only module that imports it), so chats,
// messages, call records and profiles survive a restart. The web build uses store.ts (memory) instead.
import { openDatabaseSync } from 'expo-sqlite';

import { containsFolded, MemoryChatStore } from './memoryStore';
import {
  type AccountProfile,
  type CallRecord,
  type Chat,
  type ChatMessage,
  type ChatStore,
  type NewCallRecord,
  type NewChat,
  type NewMessage,
} from './models';

export { MemoryChatStore };

export type SqlValue = string | number | null;

/** The synchronous calls of expo-sqlite's SQLiteDatabase that the store uses. */
export interface SqlDatabase {
  execSync(sql: string): void;
  runSync(sql: string, params: SqlValue[]): { lastInsertRowId: number; changes: number };
  getAllSync<T>(sql: string, params: SqlValue[]): T[];
}

const SCHEMA = `
CREATE TABLE IF NOT EXISTS profiles (
  seq INTEGER PRIMARY KEY AUTOINCREMENT, user TEXT NOT NULL UNIQUE, domain TEXT NOT NULL, port INTEGER NOT NULL,
  transportRaw TEXT NOT NULL, caFileName TEXT, registers INTEGER NOT NULL, profileName TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS chats (
  id INTEGER PRIMARY KEY AUTOINCREMENT, accountUser TEXT NOT NULL, peer TEXT NOT NULL, lastActivity REAL NOT NULL,
  unread INTEGER NOT NULL, name TEXT);
CREATE TABLE IF NOT EXISTS messages (
  id INTEGER PRIMARY KEY AUTOINCREMENT, chatId INTEGER NOT NULL, coreID TEXT, outgoing INTEGER NOT NULL,
  text TEXT NOT NULL, date REAL NOT NULL, stateRaw TEXT NOT NULL, failureReason TEXT, encrypted INTEGER NOT NULL,
  isSystem INTEGER NOT NULL, repeatCount INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS messages_chat ON messages (chatId);
CREATE TABLE IF NOT EXISTS calls (
  id INTEGER PRIMARY KEY AUTOINCREMENT, accountUser TEXT NOT NULL, peer TEXT NOT NULL, directionRaw TEXT NOT NULL,
  video INTEGER NOT NULL, start REAL NOT NULL, duration REAL NOT NULL);
`;

type Row<T> = { [K in keyof T]: T[K] extends boolean ? number : T[K] };

const bool = (value: boolean): number => (value ? 1 : 0);

const profileOf = (row: Row<AccountProfile>): AccountProfile => ({
  user: row.user,
  domain: row.domain,
  port: row.port,
  transportRaw: row.transportRaw,
  caFileName: row.caFileName,
  registers: row.registers !== 0,
  profileName: row.profileName,
});

const chatOf = (row: Chat): Chat => ({
  id: row.id,
  accountUser: row.accountUser,
  peer: row.peer,
  lastActivity: row.lastActivity,
  unread: row.unread,
  name: row.name,
});

const messageOf = (row: Row<ChatMessage>): ChatMessage => ({
  id: row.id,
  chatId: row.chatId,
  coreID: row.coreID,
  outgoing: row.outgoing !== 0,
  text: row.text,
  date: row.date,
  stateRaw: row.stateRaw,
  failureReason: row.failureReason,
  encrypted: row.encrypted !== 0,
  isSystem: row.isSystem !== 0,
  repeatCount: row.repeatCount,
});

const callOf = (row: Row<CallRecord>): CallRecord => ({
  id: row.id,
  accountUser: row.accountUser,
  peer: row.peer,
  directionRaw: row.directionRaw,
  video: row.video !== 0,
  start: row.start,
  duration: row.duration,
});

export class SqliteChatStore implements ChatStore {
  constructor(private readonly db: SqlDatabase) {
    db.execSync(SCHEMA);
  }

  profiles(): AccountProfile[] {
    return this.db.getAllSync<Row<AccountProfile>>('SELECT * FROM profiles ORDER BY seq', []).map(profileOf);
  }

  saveProfile(p: AccountProfile): void {
    this.db.runSync(
      `INSERT INTO profiles (user, domain, port, transportRaw, caFileName, registers, profileName)
       VALUES (?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(user) DO UPDATE SET domain = excluded.domain, port = excluded.port,
         transportRaw = excluded.transportRaw, caFileName = excluded.caFileName, registers = excluded.registers,
         profileName = excluded.profileName`,
      [p.user, p.domain, p.port, p.transportRaw, p.caFileName, bool(p.registers), p.profileName],
    );
  }

  deleteProfile(user: string): void {
    this.db.runSync('DELETE FROM profiles WHERE user = ?', [user]);
  }

  addChat(chat: NewChat): Chat {
    const row = { lastActivity: Date.now(), unread: 0, name: null, ...chat };
    const { lastInsertRowId } = this.db.runSync(
      'INSERT INTO chats (accountUser, peer, lastActivity, unread, name) VALUES (?, ?, ?, ?, ?)',
      [row.accountUser, row.peer, row.lastActivity, row.unread, row.name],
    );
    return { ...row, id: lastInsertRowId };
  }

  chat(accountUser: string, peer: string): Chat | null {
    const rows = this.db.getAllSync<Chat>('SELECT * FROM chats WHERE accountUser = ? AND peer = ? LIMIT 1', [
      accountUser,
      peer,
    ]);
    return rows.length > 0 ? chatOf(rows[0]) : null;
  }

  updateChat(chat: Chat): void {
    this.db.runSync('UPDATE chats SET accountUser = ?, peer = ?, lastActivity = ?, unread = ?, name = ? WHERE id = ?', [
      chat.accountUser,
      chat.peer,
      chat.lastActivity,
      chat.unread,
      chat.name,
      chat.id,
    ]);
  }

  chats(search: string): Chat[] {
    const all = this.db.getAllSync<Chat>('SELECT * FROM chats ORDER BY lastActivity DESC', []).map(chatOf);
    const needle = search.trim().toLocaleLowerCase();
    if (needle === '') return all;
    // SQLite's LIKE folds ASCII only, so texts are matched here (Ukrainian names and texts fold too).
    const byText = new Set(
      this.db
        .getAllSync<{ chatId: number; text: string }>('SELECT chatId, text FROM messages', [])
        .filter((m) => containsFolded(m.text, needle))
        .map((m) => m.chatId),
    );
    return all.filter(
      (chat) => containsFolded(chat.peer, needle) || containsFolded(chat.name ?? '', needle) || byText.has(chat.id),
    );
  }

  name(user: string, peer: string): string | null {
    return this.chat(user, peer)?.name ?? null;
  }

  deleteChats(accountUser: string): void {
    this.db.runSync('DELETE FROM messages WHERE chatId IN (SELECT id FROM chats WHERE accountUser = ?)', [accountUser]);
    this.db.runSync('DELETE FROM chats WHERE accountUser = ?', [accountUser]);
  }

  addMessage(chatId: number, m: NewMessage): ChatMessage {
    const { lastInsertRowId } = this.db.runSync(
      `INSERT INTO messages (chatId, coreID, outgoing, text, date, stateRaw, failureReason, encrypted, isSystem, repeatCount)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      [chatId, m.coreID, bool(m.outgoing), m.text, m.date, m.stateRaw, m.failureReason, bool(m.encrypted), bool(m.isSystem), m.repeatCount],
    );
    return { ...m, id: lastInsertRowId, chatId };
  }

  messages(chatId: number): ChatMessage[] {
    return this.db
      .getAllSync<Row<ChatMessage>>('SELECT * FROM messages WHERE chatId = ? ORDER BY date, id', [chatId])
      .map(messageOf);
  }

  updateMessage(m: ChatMessage): void {
    this.db.runSync(
      `UPDATE messages SET chatId = ?, coreID = ?, outgoing = ?, text = ?, date = ?, stateRaw = ?, failureReason = ?,
         encrypted = ?, isSystem = ?, repeatCount = ? WHERE id = ?`,
      [m.chatId, m.coreID, bool(m.outgoing), m.text, m.date, m.stateRaw, m.failureReason, bool(m.encrypted), bool(m.isSystem), m.repeatCount, m.id],
    );
  }

  addCall(record: NewCallRecord): CallRecord {
    const { direction, ...rest } = record;
    const { lastInsertRowId } = this.db.runSync(
      'INSERT INTO calls (accountUser, peer, directionRaw, video, start, duration) VALUES (?, ?, ?, ?, ?, ?)',
      [rest.accountUser, rest.peer, direction, bool(rest.video), rest.start, rest.duration],
    );
    return { ...rest, directionRaw: direction, id: lastInsertRowId };
  }

  calls(): CallRecord[] {
    return this.db.getAllSync<Row<CallRecord>>('SELECT * FROM calls ORDER BY start DESC', []).map(callOf);
  }

  deleteCalls(accountUser: string): void {
    this.db.runSync('DELETE FROM calls WHERE accountUser = ?', [accountUser]);
  }
}

/** The plain path expo-sqlite takes for a directory: a `file://` URI without its scheme, escapes undone, no trailing slash. */
export function databaseDirectory(directory: string): string {
  const path = directory.startsWith('file://') ? decodeURIComponent(directory.slice('file://'.length)) : directory;
  return path.length > 1 ? path.replace(/\/+$/, '') : path;
}

/**
 * The app's store: `messenger.db` in the run's data directory (Swift `<dataDirectory>/Messenger.store`), so a run with
 * its own data-dir has its own chats and profiles, and a restart with the same data-dir finds them again.
 */
export function openChatStore(dataDirectory: string): ChatStore {
  return new SqliteChatStore(openDatabaseSync('messenger.db', undefined, databaseDirectory(dataDirectory)));
}
