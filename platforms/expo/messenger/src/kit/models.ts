// The app's stored data (Swift MessengerKit/Store/Models.swift) and the store over it (Store/ChatStore.swift).
// Dates are milliseconds since 1970. Enums are stored as their raw strings and read through the typed accessors.

export type DeliveryState = 'sending' | 'sent' | 'delivered' | 'failed';
export type CallDirection = 'incoming' | 'outgoing' | 'missed';

/** One account of the app. The password is never stored here (see the secret store). */
export interface AccountProfile {
  user: string;
  domain: string;
  port: number;
  transportRaw: string;
  caFileName: string | null;
  registers: boolean;
  profileName: string;
}

/** The conversation of one account with one peer. */
export interface Chat {
  id: number;
  accountUser: string;
  peer: string;
  lastActivity: number;
  unread: number;
  /** The person's name as the user of the account typed it; null when there is none. */
  name: string | null;
}

export interface ChatMessage {
  /** The app's own id of the message (Swift `localID`). */
  id: number;
  chatId: number;
  /** The SDK's message id, once the send was accepted. */
  coreID: string | null;
  outgoing: boolean;
  text: string;
  date: number;
  stateRaw: string;
  failureReason: string | null;
  encrypted: boolean;
  isSystem: boolean;
  /** How many undecryptable events a system row stands for (1 for every other row); its `date` is the last one's. */
  repeatCount: number;
}

export interface CallRecord {
  id: number;
  accountUser: string;
  peer: string;
  directionRaw: string;
  video: boolean;
  start: number;
  /** Seconds. */
  duration: number;
}

export type NewChat = Pick<Chat, 'accountUser' | 'peer'> & Partial<Pick<Chat, 'lastActivity' | 'unread' | 'name'>>;
export type NewMessage = Omit<ChatMessage, 'id' | 'chatId'>;
export type NewCallRecord = Omit<CallRecord, 'id' | 'directionRaw'> & { direction: CallDirection };

const deliveryStates: readonly string[] = ['sending', 'sent', 'delivered', 'failed'];
const callDirections: readonly string[] = ['incoming', 'outgoing', 'missed'];

/** An unknown stored value reads as `failed`, never as a success. */
export function deliveryState(message: Pick<ChatMessage, 'stateRaw'>): DeliveryState {
  return deliveryStates.includes(message.stateRaw) ? (message.stateRaw as DeliveryState) : 'failed';
}

/** An unknown stored value reads as `missed`. */
export function callDirection(record: Pick<CallRecord, 'directionRaw'>): CallDirection {
  return callDirections.includes(record.directionRaw) ? (record.directionRaw as CallDirection) : 'missed';
}

/** A message to store, with the defaults of Swift `ChatMessage.init`. */
export function newMessage(fields: {
  outgoing: boolean;
  text: string;
  date: number;
  state: DeliveryState;
  coreID?: string | null;
  failureReason?: string | null;
  encrypted?: boolean;
  isSystem?: boolean;
}): NewMessage {
  return {
    coreID: fields.coreID ?? null,
    outgoing: fields.outgoing,
    text: fields.text,
    date: fields.date,
    stateRaw: fields.state,
    failureReason: fields.failureReason ?? null,
    encrypted: fields.encrypted ?? true,
    isSystem: fields.isSystem ?? false,
    repeatCount: 1,
  };
}

/** How the app shows the peer: by name, else by number. */
export function chatTitle(chat: Pick<Chat, 'peer' | 'name'>): string {
  const name = chat.name?.trim() ?? '';
  return name === '' ? chat.peer : name;
}

/** How the call log shows the peer: by the name in `chats` under the same account, else by number. */
export function callTitle(record: Pick<CallRecord, 'accountUser' | 'peer'>, chats: readonly Chat[]): string {
  const chat = chats.find((c) => c.accountUser === record.accountUser && c.peer === record.peer);
  return chat ? chatTitle(chat) : record.peer;
}

/** The app's store: profiles, chats, their messages and the call log. Every read returns copies. */
export interface ChatStore {
  /** Every profile, in the order they were first saved. */
  profiles(): AccountProfile[];
  /** Adds the profile, or replaces the one with the same user. */
  saveProfile(profile: AccountProfile): void;
  deleteProfile(user: string): void;

  addChat(chat: NewChat): Chat;
  chat(accountUser: string, peer: string): Chat | null;
  /** Writes the chat's fields (found by id). */
  updateChat(chat: Chat): void;
  /**
   * Chats whose peer, name or any message text contains `search` (case-insensitive), newest activity first.
   * An empty (or blank) search returns all chats.
   */
  chats(search: string): Chat[];
  /** The name the account's user gave the peer; null when there is none. */
  name(user: string, peer: string): string | null;
  /** Deletes the account's chats and their messages. */
  deleteChats(accountUser: string): void;

  addMessage(chatId: number, message: NewMessage): ChatMessage;
  /** The chat's messages, oldest first. */
  messages(chatId: number): ChatMessage[];
  /** Writes the message's fields (found by id). */
  updateMessage(message: ChatMessage): void;

  addCall(record: NewCallRecord): CallRecord;
  /** The call log, newest first. */
  calls(): CallRecord[];
  deleteCalls(accountUser: string): void;
}
