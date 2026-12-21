// The logic of the chat list and of the new-chat field (Swift MessengerKit/Chat/ChatList.swift).
// The clock, time zone and locale are injected; dates are milliseconds since 1970.
import { type Chat, type ChatStore, chatTitle } from './models';

/** What the conversation screen opens: one account's chat with one peer. A chat that does not exist yet is made by the first message. */
export interface ChatTarget {
  user: string;
  peer: string;
}

/** Why the new-chat field was refused. */
export type NewChatRefusal = 'empty' | 'hasSpaces';

/** The refusal's key in the Chats table. */
export function newChatRefusalKey(reason: NewChatRefusal): 'newchat.error.empty' | 'newchat.error.spaces' {
  return reason === 'empty' ? 'newchat.error.empty' : 'newchat.error.spaces';
}

export type NewChatResolution = { kind: 'existing'; target: ChatTarget } | { kind: 'new'; target: ChatTarget };

export type Resolved = { ok: true; value: NewChatResolution } | { ok: false; reason: NewChatRefusal };

/** One row of the chat list. */
export interface ChatRow {
  chat: Chat;
  target: ChatTarget;
  peer: string;
  /** The peer's name, or the number when there is none. */
  title: string;
  /** The newest text of the chat (empty for a chat without messages). */
  lastMessage: string;
  time: string;
  /** The unread count, or null when there is none (no badge). */
  badge: number | null;
}

const DAY_MS = 86_400_000;

function localParts(ms: number, timeZone: string): { y: number; m: number; d: number; offset: number } {
  const parts = new Intl.DateTimeFormat('en-US', {
    timeZone, hourCycle: 'h23', year: 'numeric', month: 'numeric', day: 'numeric', hour: 'numeric', minute: 'numeric', second: 'numeric',
  }).formatToParts(new Date(ms));
  const n = (type: string): number => Number(parts.find((p) => p.type === type)?.value);
  const asUtc = Date.UTC(n('year'), n('month') - 1, n('day'), n('hour'), n('minute'), n('second'));
  return { y: n('year'), m: n('month'), d: n('day'), offset: asUtc - Math.floor(ms / 1000) * 1000 };
}

/** The instant the calendar day of `ms` starts in `timeZone`. */
export function startOfDay(ms: number, timeZone: string): number {
  const { y, m, d } = localParts(ms, timeZone);
  const midnight = Date.UTC(y, m - 1, d);
  const first = midnight - localParts(midnight, timeZone).offset;
  return midnight - localParts(first, timeZone).offset;
}

/** The calendar day of `ms` in `timeZone`, as a day number (so that neighbouring days differ by 1). */
function dayNumber(ms: number, timeZone: string): number {
  const { y, m, d } = localParts(ms, timeZone);
  return Date.UTC(y, m - 1, d) / DAY_MS;
}

/** A time for today, `yesterday` (or the locale's word) for the day before, a short date for anything older. */
export function timeText(ms: number, now: number, timeZone: string, locale: string, yesterday?: string): string {
  const days = dayNumber(now, timeZone) - dayNumber(ms, timeZone);
  if (days === 0) {
    // Engines differ on the space before AM/PM (ICU 72+ uses U+202F, others a plain or no-break space): always U+202F, as iOS.
    return new Intl.DateTimeFormat(locale, { timeStyle: 'short', timeZone }).format(ms).replace(/[\u00A0\u202F ](?=[AP]M$)/iu, '\u202F');
  }
  if (days === 1) {
    return yesterday ?? new Intl.RelativeTimeFormat(locale, { numeric: 'auto' }).format(-1, 'day');
  }
  return new Intl.DateTimeFormat(locale, { dateStyle: 'short', timeZone }).format(ms);
}

export interface ChatListOptions {
  now?: () => number;
  /** An IANA zone, e.g. "UTC" or "Europe/Kyiv". */
  timeZone?: string;
  /** A BCP 47 tag, e.g. "en-US". */
  locale?: string;
  /** The word for the day before, from the Chats table (the system formatter spells it "Учора" in Ukrainian, where the app says "Вчора"). */
  yesterday?: string;
}

export class ChatList {
  private readonly now: () => number;
  private readonly timeZone: string;
  private readonly locale: string;
  private readonly yesterday?: string;

  constructor(
    private readonly store: ChatStore,
    options: ChatListOptions = {},
  ) {
    this.now = options.now ?? Date.now;
    this.timeZone = options.timeZone ?? Intl.DateTimeFormat().resolvedOptions().timeZone;
    this.locale = options.locale ?? Intl.DateTimeFormat().resolvedOptions().locale;
    this.yesterday = options.yesterday;
  }

  /** The rows for `search`, in the order of `ChatStore.chats` (an empty search is every chat). */
  rows(search: string): ChatRow[] {
    const current = this.now();
    return this.store.chats(search).map((chat) => {
      let last: { text: string; date: number } | undefined;
      for (const m of this.store.messages(chat.id)) {
        if (!m.isSystem && (last === undefined || m.date >= last.date)) last = m;
      }
      return {
        chat,
        target: { user: chat.accountUser, peer: chat.peer },
        peer: chat.peer,
        title: chatTitle(chat),
        lastMessage: last?.text ?? '',
        time: timeText(chat.lastActivity, current, this.timeZone, this.locale, this.yesterday),
        badge: chat.unread > 0 ? chat.unread : null,
      };
    });
  }

  /**
   * Checks what was typed in the new-chat field for `user`'s account. Accepts a bare user, "sip:user" and "sip:user@host"
   * (the host is dropped); the result is an existing chat with that peer or a new target.
   */
  resolve(input: string, user: string): Resolved {
    let text = input.trim();
    if (text.toLowerCase().startsWith('sip:')) text = text.slice(4);
    const at = text.indexOf('@');
    if (at >= 0) text = text.slice(0, at);
    if (text === '') return { ok: false, reason: 'empty' };
    if (/\s/u.test(text)) return { ok: false, reason: 'hasSpaces' };
    const target = { user, peer: text };
    const exists = this.store.chat(user, text) !== null;
    return { ok: true, value: { kind: exists ? 'existing' : 'new', target } };
  }
}
