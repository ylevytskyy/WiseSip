// The ChatStore kept in memory: the web build's store and the one the tests use. It lives in its own module so that
// both store.ts (web) and store.native.ts (iOS, Android, Jest) can export it: inside store.native.ts, './store'
// resolves to the native file itself.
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

/** True when `haystack` contains `needle`, ignoring case (`needle` already lower-cased). */
export const containsFolded = (haystack: string, needle: string): boolean => haystack.toLocaleLowerCase().includes(needle);

export class MemoryChatStore implements ChatStore {
  private profileRows: AccountProfile[] = [];
  private chatRows: Chat[] = [];
  private messageRows: ChatMessage[] = [];
  private callRows: CallRecord[] = [];
  private nextId = 1;

  profiles(): AccountProfile[] {
    return this.profileRows.map((p) => ({ ...p }));
  }

  saveProfile(profile: AccountProfile): void {
    const index = this.profileRows.findIndex((p) => p.user === profile.user);
    if (index >= 0) this.profileRows[index] = { ...profile };
    else this.profileRows.push({ ...profile });
  }

  deleteProfile(user: string): void {
    this.profileRows = this.profileRows.filter((p) => p.user !== user);
  }

  addChat(chat: NewChat): Chat {
    const row: Chat = { id: this.nextId++, lastActivity: Date.now(), unread: 0, name: null, ...chat };
    this.chatRows.push(row);
    return { ...row };
  }

  chat(accountUser: string, peer: string): Chat | null {
    const row = this.chatRows.find((c) => c.accountUser === accountUser && c.peer === peer);
    return row ? { ...row } : null;
  }

  updateChat(chat: Chat): void {
    const index = this.chatRows.findIndex((c) => c.id === chat.id);
    if (index >= 0) this.chatRows[index] = { ...chat };
  }

  chats(search: string): Chat[] {
    const needle = search.trim().toLocaleLowerCase();
    const all = [...this.chatRows].sort((a, b) => b.lastActivity - a.lastActivity);
    const found =
      needle === ''
        ? all
        : all.filter(
            (chat) =>
              containsFolded(chat.peer, needle) ||
              containsFolded(chat.name ?? '', needle) ||
              this.messageRows.some((m) => m.chatId === chat.id && containsFolded(m.text, needle)),
          );
    return found.map((c) => ({ ...c }));
  }

  name(user: string, peer: string): string | null {
    return this.chatRows.find((c) => c.accountUser === user && c.peer === peer)?.name ?? null;
  }

  deleteChats(accountUser: string): void {
    const gone = new Set(this.chatRows.filter((c) => c.accountUser === accountUser).map((c) => c.id));
    this.chatRows = this.chatRows.filter((c) => !gone.has(c.id));
    this.messageRows = this.messageRows.filter((m) => !gone.has(m.chatId));
  }

  addMessage(chatId: number, message: NewMessage): ChatMessage {
    const row: ChatMessage = { ...message, id: this.nextId++, chatId };
    this.messageRows.push(row);
    return { ...row };
  }

  messages(chatId: number): ChatMessage[] {
    return this.messageRows
      .filter((m) => m.chatId === chatId)
      .sort((a, b) => a.date - b.date || a.id - b.id)
      .map((m) => ({ ...m }));
  }

  updateMessage(message: ChatMessage): void {
    const index = this.messageRows.findIndex((m) => m.id === message.id);
    if (index >= 0) this.messageRows[index] = { ...message };
  }

  addCall(record: NewCallRecord): CallRecord {
    const { direction, ...rest } = record;
    const row: CallRecord = { ...rest, directionRaw: direction, id: this.nextId++ };
    this.callRows.push(row);
    return { ...row };
  }

  calls(): CallRecord[] {
    return [...this.callRows].sort((a, b) => b.start - a.start).map((c) => ({ ...c }));
  }

  deleteCalls(accountUser: string): void {
    this.callRows = this.callRows.filter((c) => c.accountUser !== accountUser);
  }
}
