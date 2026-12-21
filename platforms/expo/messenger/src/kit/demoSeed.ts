// Sample chats and calls for the screenshots (`seed`; Swift MessengerKit/Automation/DemoSeed.swift): three peers, 1212 to
// 1214, with neutral first names and everyday texts. It fills an empty store only; a store that holds a chat or a call
// is left as it is.
import { type CallDirection, type ChatStore, newMessage } from './models';

interface Line {
  outgoing: boolean;
  text: string;
  /** Milliseconds before `now`. */
  ago: number;
}

interface Call {
  peer: string;
  direction: CallDirection;
  video: boolean;
  ago: number;
  /** Seconds. */
  duration: number;
}

const minute = 60_000;
const hour = 60 * minute;
const day = 24 * hour;

const lines: Record<string, Line[]> = {
  Alex: [
    { outgoing: false, text: 'Hi! Are we still on for lunch?', ago: 40 * minute },
    { outgoing: true, text: 'Yes, see you at noon, Alex.', ago: 34 * minute },
    { outgoing: false, text: 'Great, I will book a table.', ago: 25 * minute },
  ],
  Sam: [
    { outgoing: true, text: 'Thanks for the photos, Sam!', ago: day + 3 * hour },
    { outgoing: false, text: 'Any time. More to come.', ago: day + 2 * hour },
    { outgoing: false, text: 'Did you get the last one?', ago: day + hour },
  ],
  Robin: [
    { outgoing: false, text: 'Robin here. The meeting moved to Friday.', ago: 4 * day + 2 * hour },
    { outgoing: true, text: 'Noted, Robin. Friday works.', ago: 4 * day + hour },
    { outgoing: false, text: 'Perfect.', ago: 4 * day },
  ],
};

const calls: Call[] = [
  { peer: '1212', direction: 'missed', video: false, ago: 2 * hour, duration: 0 },
  { peer: '1213', direction: 'outgoing', video: true, ago: day + 5 * hour, duration: 754 },
  { peer: '1214', direction: 'incoming', video: false, ago: 3 * day, duration: 95 },
  { peer: '1212', direction: 'incoming', video: true, ago: 5 * day, duration: 1210 },
];

export const DemoSeed = {
  contacts: [
    { peer: '1212', name: 'Alex' },
    { peer: '1213', name: 'Sam' },
    { peer: '1214', name: 'Robin' },
  ] as readonly { peer: string; name: string }[],

  /**
   * Fills the store for `user` with the sample chats and calls, dated back from `now` (ms since 1970). Returns false,
   * and changes nothing, when the store already holds a chat or a call.
   */
  apply(store: ChatStore, user: string, now: number): boolean {
    if (store.chats('').length > 0 || store.calls().length > 0) return false;
    for (const contact of DemoSeed.contacts) {
      const seeded = lines[contact.name].map((line) => ({
        outgoing: line.outgoing,
        text: line.text,
        date: now - line.ago,
        state: line.outgoing ? ('delivered' as const) : ('sent' as const),
      }));
      const chat = store.addChat({
        accountUser: user,
        peer: contact.peer,
        name: contact.name,
        lastActivity: Math.max(...seeded.map((m) => m.date)),
        // The newest chat of the day shows an unread badge.
        unread: contact.peer === '1212' ? 2 : 0,
      });
      for (const message of seeded) store.addMessage(chat.id, newMessage(message));
    }
    for (const call of calls) {
      store.addCall({
        accountUser: user,
        peer: call.peer,
        direction: call.direction,
        video: call.video,
        start: now - call.ago,
        duration: call.duration,
      });
    }
    return true;
  },
};
