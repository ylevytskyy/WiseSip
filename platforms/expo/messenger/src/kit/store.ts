// The ChatStore on the web: kept in memory (store.native.ts is the SQLite one on iOS and Android).
import { MemoryChatStore } from './memoryStore';
import { type ChatStore } from './models';

export { MemoryChatStore };

/** The app's store; on the web it lasts as long as the page (the data directory names no place there). */
export function openChatStore(_dataDirectory: string): ChatStore {
  return new MemoryChatStore();
}
