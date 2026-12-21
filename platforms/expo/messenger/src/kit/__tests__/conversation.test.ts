// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/ConversationTests.swift (case names kept).
// Every test runs in the UTC zone, in December 2026.
import en from '../../l10n/en';
import uk from '../../l10n/uk';
import {
  banner, banners, chatFor, ComposerState, failure, groups, keyChangeNote, mark, noteFor, noteKey,
  offersRetry, sendKeyAction, showsUnencryptedMark, textOf, udpTextLimitBytes, undecryptableText,
} from '../conversation';
import { MemoryChatStore } from '../memoryStore';
import { type ChatMessage, type DeliveryState } from '../models';

const date = (day: number, hour = 12): number => Date.UTC(2026, 11, day, hour);
const startOfDay = (day: number): number => Date.UTC(2026, 11, day);

let nextId = 1;
function msg(
  text: string,
  at: number,
  o: { outgoing?: boolean; state?: DeliveryState; encrypted?: boolean; system?: boolean; reason?: string } = {},
): ChatMessage {
  return {
    id: nextId++, chatId: 1, coreID: null, outgoing: o.outgoing ?? false, text, date: at, stateRaw: o.state ?? 'sent',
    failureReason: o.reason ?? null, encrypted: o.encrypted ?? true, isSystem: o.system ?? false, repeatCount: 1,
  };
}

const bytes = (char: string, n: number) => new ComposerState(char.repeat(n));

describe('Conversation', () => {
  it('messagesAcrossThreeDaysGroupInOrderWithSides', () => {
    const list = [
      msg('c', date(10, 9), { outgoing: true }), msg('a', date(8, 20)), msg('b', date(9, 8), { outgoing: true }),
      msg('a2', date(8, 21), { outgoing: true }),
    ];
    const result = groups(list, 'UTC');
    expect(result.map((g) => g.day)).toEqual([startOfDay(8), startOfDay(9), startOfDay(10)]);
    expect(result.map((g) => g.items.map((i) => i.message.text))).toEqual([['a', 'a2'], ['b'], ['c']]);
    expect(result[0].items.map((i) => i.side)).toEqual(['leading', 'trailing']);
    expect(result[1].items[0].side).toBe('trailing');
  });

  it('aDayStartsAtMidnightOfTheGivenTimeZone', () => {
    // 23:30 UTC on 8 Dec is 01:30 on 9 Dec in Kyiv (UTC+2 in winter): the day starts at 22:00 UTC on the 8th.
    const result = groups([msg('x', Date.UTC(2026, 11, 8, 23, 30))], 'Europe/Kyiv');
    expect(result.map((g) => g.day)).toEqual([Date.UTC(2026, 11, 8, 22)]);
  });

  it('aChatThatDoesNotExistYetFindsNoMessagesByAccountAndPeer', () => {
    const store = new MemoryChatStore();
    const target = { user: '1211', peer: '1212' };
    expect(chatFor(target, store)).toBeNull();
    const chat = store.addChat({ accountUser: '1211', peer: '1212' });
    expect(chatFor(target, store)?.id).toBe(chat.id);
    expect(chatFor({ user: '1213', peer: '1212' }, store)).toBeNull();
  });

  it('eachDeliveryStateHasItsMarkAndOnlyAFailedOutgoingOffersRetry', () => {
    const out = (state: DeliveryState) => msg('x', date(1), { outgoing: true, state });
    expect(mark(out('sending'))).toBe('clock');
    expect(mark(out('sent'))).toBe('oneTick');
    expect(mark(out('delivered'))).toBe('twoTicks');
    expect(mark(out('failed'))).toBe('warning');
    expect(mark(msg('x', date(1)))).toBeNull(); // incoming: no mark
    for (const state of ['sending', 'sent', 'delivered'] as const) expect(offersRetry(out(state))).toBe(false);
    expect(offersRetry(out('failed'))).toBe(true);
    expect(offersRetry(msg('x', date(1), { outgoing: false, state: 'failed' }))).toBe(false);
    expect(offersRetry(msg('x', date(1), { outgoing: true, state: 'failed', system: true }))).toBe(false);
  });

  it('storedKeysAreMappedToTheTableWithAFallbackToTheRawText', () => {
    expect(textOf(msg(undecryptableText, date(1), { system: true }))).toEqual({ kind: 'key', key: 'chat.undecryptable' });
    expect(textOf(msg('hello', date(1)))).toEqual({ kind: 'raw', text: 'hello' });
    expect(textOf(msg(undecryptableText, date(1)))).toEqual({ kind: 'raw', text: 'chat.undecryptable' });
    for (const refusal of ['keyChangePending', 'endToEndOff', 'tooLong']) {
      const failed = msg('x', date(1), { outgoing: true, state: 'failed', reason: refusal });
      expect(failure(failed)).toEqual({ kind: 'key', key: `failure.${refusal}` });
    }
    expect(failure(msg('x', date(1), { outgoing: true, state: 'failed', reason: 'Busy Here' }))).toEqual({ kind: 'raw', text: 'Busy Here' });
    expect(failure(msg('x', date(1), { outgoing: true, state: 'failed' }))).toBeNull();
    expect(failure(msg('x', date(1), { outgoing: true, state: 'sent', reason: 'old' }))).toBeNull();
  });

  it('theSendKeyPolicyDiffersByPlatformAndBlankTextIsNotSent', () => {
    expect(sendKeyAction({ shift: false }, 'macOS')).toBe('send');
    expect(sendKeyAction({ shift: true }, 'macOS')).toBe('newline');
    expect(sendKeyAction({ shift: false }, 'iOS')).toBe('newline');
    expect(sendKeyAction({ shift: true }, 'iOS')).toBe('newline');
    expect(new ComposerState(' \n\t ').canSend).toBe(false);
    expect(new ComposerState('').canSend).toBe(false);
    expect(new ComposerState('hi').canSend).toBe(true);
  });

  it('theByteCounterShowsPast500AndSendingStopsPast548', () => {
    const at500 = bytes('a', 500);
    expect(at500.bytesLeft).toBeNull();
    expect(at500.canSend).toBe(true);
    const at501 = bytes('a', 501);
    expect(at501.bytesLeft).toBe(47);
    expect(at501.canSend).toBe(true);
    const at548 = bytes('a', 548);
    expect(at548.bytesLeft).toBe(0);
    expect(at548.canSend).toBe(true);
    const at549 = bytes('a', 549);
    expect(at549.bytesLeft).toBe(-1);
    expect(at549.canSend).toBe(false);
    // bytes, not characters: 275 Cyrillic letters are 550 bytes
    expect(bytes('я', 275).canSend).toBe(false);
    expect(bytes('я', 274).bytesLeft).toBe(0);
  });

  it('aDraftPastAUDPAccountsLimitIsTooLongAndTheCounterShowsBeforeIt', () => {
    // Given the UDP limit (192), a 193-byte draft is too long and says by how much.
    expect(udpTextLimitBytes).toBe(192);
    const over = new ComposerState('a'.repeat(udpTextLimitBytes + 1), udpTextLimitBytes);
    expect(over.isTooLong).toBe(true);
    expect(over.canSend).toBe(false);
    expect(over.bytesLeft).toBe(-1);
    // Near the limit the counter is already there (it must not start at 500, past a limit of 192).
    const near = new ComposerState('a'.repeat(150), udpTextLimitBytes);
    expect(near.isTooLong).toBe(false);
    expect(near.canSend).toBe(true);
    expect(near.bytesLeft).toBe(42);
    // Far from it, no counter; and at the default limit nothing changes.
    expect(new ComposerState('a'.repeat(100), udpTextLimitBytes).bytesLeft).toBeNull();
    expect(bytes('a', 548).isTooLong).toBe(false);
    expect(bytes('a', 549).isTooLong).toBe(true);
  });

  it('theHeaderNoteSaysAllEncryptedUnlessAnIncomingTextIsNot', () => {
    const ok = [msg('a', date(1)), msg('b', date(1), { outgoing: true })];
    expect(noteFor(ok)).toBe('encrypted');
    expect(noteFor([])).toBe('encrypted');
    expect(noteFor([...ok, msg('plain', date(1), { encrypted: false })])).toBe('notAllEncrypted');
    expect(noteFor([...ok, msg('sys', date(1), { encrypted: false, system: true })])).toBe('encrypted');
    expect(noteKey('encrypted')).toBe('conv.note.encrypted');
    expect(noteKey('notAllEncrypted')).toBe('conv.note.mixed');
  });

  it('aPendingKeyChangeChangesWhatTheScreenShows', () => {
    expect(banner({ kind: 'unknown' })).toEqual({ kind: 'none' });
    expect(banner({ kind: 'trusted', safetyNumber: '1' })).toEqual({ kind: 'none' });
    expect(banner({ kind: 'keyChanged', safetyNumber: '42 43' })).toEqual({ kind: 'keyChanged', safetyNumber: '42 43' });
  });

  it('theScreenShowsOneBannerPerPendingKeyChangeAndNoneOtherwise', () => {
    expect(banners({ kind: 'unknown' })).toEqual([]);
    expect(banners({ kind: 'trusted', safetyNumber: '1' })).toEqual([]);
    expect(banners({ kind: 'keyChanged', safetyNumber: '42 43' })).toEqual([{ kind: 'keyChanged', safetyNumber: '42 43' }]);
  });

  it('anIncomingPlainTextInAChatWithEncryptedTextsShowsTheNotEncryptedMark', () => {
    const encrypted = msg('secret', date(1));
    const plain = msg('spoof', date(1), { encrypted: false });
    expect(plain.encrypted).toBe(false);
    expect(showsUnencryptedMark(plain)).toBe(true);
    expect(showsUnencryptedMark(encrypted)).toBe(false);
    expect(showsUnencryptedMark(msg('mine', date(1), { outgoing: true }))).toBe(false);
    expect(showsUnencryptedMark(msg('row', date(1), { encrypted: false, system: true }))).toBe(false);
  });

  it('eachKnownFailureReasonIsALocalisedKeyPresentInBothLanguages', () => {
    const known: Record<string, string> = {
      'queue full': 'failure.queueFull', 'no key bundle': 'failure.noKeyBundle',
      'no session with the new key': 'failure.noSession', 'the phone stopped': 'failure.phoneStopped',
      'the phone is not registered': 'failure.notRegistered', 'the message was refused': 'failure.refused',
      timeout: 'failure.timeout', invalidArgument: 'failure.invalidArgument',
      notRegistered: 'failure.notRegistered', stopped: 'failure.phoneStopped',
    };
    for (const [reason, key] of Object.entries(known)) {
      const failed = msg('x', date(1), { outgoing: true, state: 'failed', reason });
      expect(failure(failed)).toEqual({ kind: 'key', key });
      expect(Object.keys(en)).toContain(key);
      expect(Object.keys(uk)).toContain(key);
    }
    expect(failure(msg('x', date(1), { outgoing: true, state: 'failed', reason: 'Busy Here' }))).toEqual({ kind: 'raw', text: 'Busy Here' });
  });

  it('aRefusedKeyChangeDecisionShowsALocalisedNoteAndNothingElseDoes', () => {
    expect(keyChangeNote(null)).toBeNull();
    expect(keyChangeNote('invalidArgument')).toEqual({ kind: 'key', key: 'conv.keychange.refused' });
    expect(keyChangeNote('Busy Here')).toEqual({ kind: 'raw', text: 'Busy Here' });
    for (const table of [en, uk] as Record<string, string>[]) {
      for (const key of ['conv.keychange.refused', 'chat.undecryptable.many', 'conv.unencrypted']) expect(table[key]).toBeDefined();
    }
  });

  it('aCollapsedUndecryptableRowShowsItsCount', () => {
    const one = msg(undecryptableText, date(1), { system: true });
    const many = { ...msg(undecryptableText, date(1), { system: true }), repeatCount: 3 };
    expect(textOf(one)).toEqual({ kind: 'key', key: 'chat.undecryptable' });
    expect(textOf(many)).toEqual({ kind: 'keyCount', key: 'chat.undecryptable.many', count: 3 });
  });

  it('everyKeyTheConversationUsesIsInBothLanguages', () => {
    const keys = ['chat.undecryptable', 'conv.note.encrypted', 'conv.note.mixed', 'failure.keyChangePending', 'failure.endToEndOff', 'failure.tooLong'];
    for (const table of [en, uk] as Record<string, string>[]) for (const key of keys) expect(table[key]).toBeDefined();
  });
});
