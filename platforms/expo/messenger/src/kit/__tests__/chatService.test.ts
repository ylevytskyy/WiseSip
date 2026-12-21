// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/ChatServiceTests.swift (case names kept).
import type { PhoneErrorCode } from 'wisesip-expo/src/types';

import { ChatService } from '../chatService';
import { ComposerState, textLimitBytes, udpTextLimitBytes } from '../conversation';
import { MemoryChatStore } from '../memoryStore';
import { type ChatMessage, type ChatStore, deliveryState, newMessage } from '../models';
import { FakeChatBackend, sendFailure } from './fakes/fakeChatBackend';

interface Rig {
  backend: FakeChatBackend;
  store: ChatStore;
  service: ChatService;
  clock: { now: number };
}

function rig(): Rig {
  const backend = new FakeChatBackend();
  const store = new MemoryChatStore();
  const clock = { now: 1_000_000 };
  return { backend, store, service: new ChatService(backend, store, () => clock.now), clock };
}

const messagesOf = (store: ChatStore, user = '1211', peer = '1212'): ChatMessage[] => {
  const chat = store.chat(user, peer);
  return chat ? store.messages(chat.id) : [];
};

function only(store: ChatStore, user = '1211', peer = '1212'): ChatMessage {
  const messages = messagesOf(store, user, peer);
  if (messages.length === 0) throw new Error(`no message in ${user}/${peer}`);
  return messages[0];
}

/**
 * A refusal shaped as `wisesip-expo`'s `PhoneException` (name and `error`). The class itself cannot be loaded in this
 * app's Jest: the module's sources sit outside the app and their Babel helpers do not resolve from there.
 */
class PhoneException extends Error {
  readonly error: PhoneErrorCode;
  constructor(error: PhoneErrorCode) {
    super(`The Core refused the command: ${error}`);
    this.name = 'PhoneException';
    this.error = error;
  }
}

function addAccount(store: ChatStore, user: string, transport: string): void {
  store.saveProfile({
    user,
    domain: 'pbx.example',
    port: 5060,
    transportRaw: transport,
    caFileName: null,
    registers: true,
    profileName: '',
  });
}

describe('ChatService', () => {
  // 1
  it('aSendGoesSendingThenSentWithTheReceiptIdAndDeliveredMakesItDelivered', async () => {
    const { backend, store, service } = rig();
    backend.outcomes = [{ id: 'p/7' }];
    let seenDuringSend: string | null = null;
    backend.duringSend = () => {
      seenDuringSend = deliveryState(only(store));
    };
    await service.send('hi', '1212', '1211');
    const message = only(store);
    expect(seenDuringSend).toBe('sending');
    expect(deliveryState(message)).toBe('sent');
    expect(message.coreID).toBe('p/7');
    expect(message.outgoing).toBe(true);
    service.handle({ type: 'delivered', user: '1211', id: 'p/7' });
    expect(deliveryState(only(store))).toBe('delivered');
  });

  it('aDeliveredThatOvertakesTheReceiptStillEndsDelivered', async () => {
    const { backend, store, service } = rig();
    backend.outcomes = [{ id: 'p/7' }];
    backend.duringSend = () => service.handle({ type: 'delivered', user: '1211', id: 'p/7' });
    await service.send('hi', '1212', '1211');
    expect(deliveryState(only(store))).toBe('delivered');
  });

  it('aDeliveredOfAnotherAccountChangesNothing', async () => {
    const { backend, store, service } = rig();
    backend.outcomes = [{ id: 'p/7' }];
    backend.duringSend = () => service.handle({ type: 'delivered', user: '1299', id: 'p/7' });
    await service.send('hi', '1212', '1211');
    service.handle({ type: 'delivered', user: '1299', id: 'p/7' });
    expect(deliveryState(only(store))).toBe('sent');
    service.handle({ type: 'delivered', user: '1211', id: 'p/7' });
    expect(deliveryState(only(store))).toBe('delivered');
  });

  it('aDeliveredEarlyForANewMessageIsKeptEvenWhenAnOlderMessageHasTheSameId', async () => {
    const { backend, store, service } = rig();
    const chat = store.addChat({ accountUser: '1211', peer: '1212' });
    store.addMessage(chat.id, newMessage({ outgoing: true, text: 'old', date: 0, state: 'delivered', coreID: 'p/7' }));
    backend.outcomes = [{ id: 'p/7' }];
    backend.duringSend = () => service.handle({ type: 'delivered', user: '1211', id: 'p/7' });
    await service.send('new', '1212', '1211');
    const fresh = messagesOf(store).find((m) => m.text === 'new');
    expect(fresh && deliveryState(fresh)).toBe('delivered');
  });
  it('retryDoesNothingUnlessTheMessageFailed', async () => {
    const { backend, store, service } = rig();
    backend.outcomes = [{ id: 'p/7' }];
    await service.send('hi', '1212', '1211');
    await service.retry(only(store));
    const message = only(store);
    expect(deliveryState(message)).toBe('sent');
    expect(message.coreID).toBe('p/7');
    expect(backend.sent).toHaveLength(1);
  });

  // 2
  it('aFailedSendStoresTheReasonAndRetryReusesTheSameMessageWithANewId', async () => {
    const { backend, store, service } = rig();
    backend.outcomes = [sendFailure({ kind: 'failed', status: 404, reason: 'Not Found' }), { id: 'p/9' }];
    await service.send('hi', '1212', '1211');
    const failed = only(store);
    expect(deliveryState(failed)).toBe('failed');
    expect(failed.failureReason).toBe('Not Found');
    await service.retry(failed);
    expect(messagesOf(store)).toHaveLength(1);
    const message = only(store);
    expect(message.id).toBe(failed.id);
    expect(deliveryState(message)).toBe('sent');
    expect(message.coreID).toBe('p/9');
    expect(message.failureReason).toBeNull();
    expect(backend.sent.map((s) => s.text)).toEqual(['hi', 'hi']);
  });

  it('aTextOverTheLimitIsRefusedTooLongWithoutCallingTheBackend', async () => {
    const { backend, store, service } = rig();
    await service.send('я'.repeat(275), '1212', '1211'); // 550 bytes
    const message = only(store);
    expect(deliveryState(message)).toBe('failed');
    expect(message.failureReason).toBe('tooLong');
    expect(backend.sent).toHaveLength(0);
    await service.send('a'.repeat(textLimitBytes), '1212', '1211');
    expect(backend.sent).toHaveLength(1);
  });

  it('aTextOf300BytesOnAUDPAccountIsRefusedTooLongNotCouldNotBeSent', async () => {
    const { backend, store, service } = rig();
    addAccount(store, '1211', 'udp');
    await service.send('a'.repeat(300), '1212', '1211');
    const message = only(store);
    expect(deliveryState(message)).toBe('failed');
    expect(message.failureReason).toBe('tooLong');
    expect(backend.sent).toHaveLength(0);
  });

  it('theCoreRefusingAShortTextOnAUDPAccountIsShownTooLongAndOnTLSItStaysInvalidArgument', async () => {
    const { backend, store, service } = rig();
    addAccount(store, '1211', 'udp');
    addAccount(store, '1213', 'tls');
    backend.outcomes = [sendFailure({ kind: 'invalidArgument' }), sendFailure({ kind: 'invalidArgument' })];
    // 100 bytes is within the floor of UDP, but long names make the Core refuse it.
    await service.send('a'.repeat(100), '1212', '1211');
    await service.send('a'.repeat(100), '1212', '1213');
    expect(only(store, '1211').failureReason).toBe('tooLong');
    expect(only(store, '1213').failureReason).toBe('invalidArgument');
  });

  it('theTextLimitFollowsTheTransportOfTheAccountAndTheComposerTakesIt', () => {
    const { store, service } = rig();
    addAccount(store, '1211', 'udp');
    addAccount(store, '1213', 'tcp');
    expect(service.textLimit('1211')).toBe(udpTextLimitBytes);
    expect(service.textLimit('1213')).toBe(textLimitBytes);
    expect(service.textLimit('9999')).toBe(textLimitBytes);
    const text = 'a'.repeat(udpTextLimitBytes + 1);
    expect(new ComposerState(text, udpTextLimitBytes).canSend).toBe(false);
    expect(new ComposerState(text).canSend).toBe(true);
  });

  it('aWrongStateWithoutAPendingKeyChangeMeansEndToEndIsOff', async () => {
    const { backend, store, service } = rig();
    backend.outcomes = [sendFailure({ kind: 'wrongState' })];
    await service.send('hi', '1212', '1211');
    const message = only(store);
    expect(deliveryState(message)).toBe('failed');
    expect(message.failureReason).toBe('endToEndOff');
  });

  it('anErrorThatIsNotASendErrorFailsTheMessageWithItsText', async () => {
    const { backend, store, service } = rig();
    backend.duringSend = () => {
      throw new Error('bridge gone');
    };
    await service.send('hi', '1212', '1211');
    const message = only(store);
    expect(deliveryState(message)).toBe('failed');
    expect(message.failureReason).toBe('bridge gone');
  });
  // 3
  it('aReceivedTextCreatesTheChatCountsUnreadAndMarkReadClearsIt', () => {
    const { store, service } = rig();
    service.handle({ type: 'received', user: '1211', from: '1212', text: 'hello', encrypted: true });
    const chat = store.chat('1211', '1212');
    expect(chat?.unread).toBe(1);
    const message = only(store);
    expect(message.text).toBe('hello');
    expect(message.encrypted).toBe(true);
    expect(message.outgoing).toBe(false);
    service.markRead(chat!);
    expect(store.chat('1211', '1212')?.unread).toBe(0);
    service.handle({ type: 'received', user: '1211', from: '1212', text: 'again', encrypted: false });
    expect(store.chat('1211', '1212')?.unread).toBe(1);
    expect(messagesOf(store)).toHaveLength(2);
    expect(messagesOf(store).find((m) => m.text === 'again')?.encrypted).toBe(false);
  });

  it('twoReceivedTextsInAClosedChatCountTwoUnread', () => {
    const { store, service } = rig();
    service.handle({ type: 'received', user: '1211', from: '1212', text: 'one', encrypted: true });
    service.handle({ type: 'received', user: '1211', from: '1212', text: 'two', encrypted: true });
    expect(store.chat('1211', '1212')?.unread).toBe(2);
  });

  it('aReceivedTextMovesTheChatToTheTopOfTheList', () => {
    const { store, service, clock } = rig();
    store.addChat({ accountUser: '1211', peer: '1212', lastActivity: clock.now - 1_000_000 });
    store.addChat({ accountUser: '1211', peer: '1213', lastActivity: clock.now - 500_000 });
    expect(store.chats('').map((c) => c.peer)).toEqual(['1213', '1212']);
    service.handle({ type: 'received', user: '1211', from: '1212', text: 'hi', encrypted: true });
    expect(store.chat('1211', '1212')?.lastActivity).toBe(clock.now);
    expect(store.chats('').map((c) => c.peer)).toEqual(['1212', '1213']);
  });

  it('undecryptableEventsOfAKnownPeerCollapseIntoOneRowWithACountAndTheLastTime', () => {
    const { store, service, clock } = rig();
    service.handle({ type: 'received', user: '1211', from: '1212', text: 'hi', encrypted: true });
    service.handle({ type: 'undecryptable', user: '1211', peer: '1212' });
    const rows = () => messagesOf(store).filter((m) => m.isSystem);
    const row = rows()[0];
    expect(row.outgoing).toBe(false);
    expect(row.text).toBe(ChatService.undecryptableText);
    expect(row.repeatCount).toBe(1);
    const first = row.date;
    clock.now += 20;
    service.handle({ type: 'undecryptable', user: '1211', peer: '1212' });
    service.handle({ type: 'undecryptable', user: '1211', peer: '1212' });
    expect(rows()).toHaveLength(1);
    expect(rows()[0].repeatCount).toBe(3);
    expect(rows()[0].date).toBeGreaterThan(first);
    expect(store.chat('1211', '1212')?.lastActivity).toBe(clock.now);
    expect(messagesOf(store)).toHaveLength(2);
  });

  it('aThousandUndecryptableEventsFromAThousandNewSendersMakeNoChatAndNoRow', () => {
    const { store, service } = rig();
    for (let n = 0; n < 1000; n++) service.handle({ type: 'undecryptable', user: '1211', peer: `9${n}` });
    expect(store.chats('')).toHaveLength(0);
  });
  it('aViewReadingTheTrustOfAPeerIsToldWhenAKeyChanges', () => {
    const { service } = rig();
    let told = 0;
    const unsubscribe = service.subscribe(() => told++);
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    expect(told).toBeGreaterThan(0);
    unsubscribe();
    const before = told;
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n2' });
    expect(told).toBe(before);
  });

  // 4
  it('aKeyChangeBlocksSendsUntilTheUserDecides', async () => {
    const { backend, store, service } = rig();
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    expect(service.trust('1211', '1212')).toEqual({ kind: 'keyChanged', safetyNumber: 'n1' });
    await service.send('hi', '1212', '1211');
    expect(only(store).failureReason).toBe('keyChangePending');
    expect(backend.sent).toHaveLength(0);
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' }); // a restart
    await service.acceptKeyChange('1211', '1212');
    expect(backend.accepted).toEqual(['n1']);
    expect(service.trust('1211', '1212')).toEqual({ kind: 'trusted', safetyNumber: 'n1' });
    await service.send('again', '1212', '1211');
    expect(backend.sent.map((s) => s.text)).toEqual(['again']);
  });

  it('rejectingAKeyChangeKeepsThePeerOnTheIdentityTrustedBefore', async () => {
    const { backend, service } = rig();
    service.handle({ type: 'trusted', user: '1211', peer: '1212', safetyNumber: 'n0' });
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    await service.rejectKeyChange('1211', '1212');
    expect(backend.rejected).toEqual(['n1']);
    expect(service.trust('1211', '1212')).toEqual({ kind: 'trusted', safetyNumber: 'n0' });
    await service.send('hi', '1212', '1211');
    expect(backend.sent.map((s) => s.text)).toEqual(['hi']);
    // A later key change is a new decision.
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n2' });
    expect(service.trust('1211', '1212')).toEqual({ kind: 'keyChanged', safetyNumber: 'n2' });
  });

  it('rejectingAKeyChangeOfAPeerNeverTrustedHereLeavesItUnknownAndSendable', async () => {
    const { backend, service } = rig();
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    await service.rejectKeyChange('1211', '1212');
    expect(service.trust('1211', '1212')).toEqual({ kind: 'unknown' });
    await service.send('hi', '1212', '1211');
    expect(backend.sent.map((s) => s.text)).toEqual(['hi']);
  });

  it('aStrayTrustedEventDoesNotClearAPendingKeyChange', async () => {
    const { backend, store, service } = rig();
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    service.handle({ type: 'trusted', user: '1211', peer: '1212', safetyNumber: 'n0' });
    expect(service.trust('1211', '1212')).toEqual({ kind: 'keyChanged', safetyNumber: 'n1' });
    await service.send('hi', '1212', '1211');
    expect(only(store).failureReason).toBe('keyChangePending');
    expect(backend.sent).toHaveLength(0);
  });

  it('decidingTheNewerOfTwoKeyChangesLeavesTheOlderBannerAndTheSendBlock', async () => {
    const { backend, store, service } = rig();
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'b' });
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'c' });
    await service.acceptKeyChange('1211', '1212'); // the newer one
    expect(backend.accepted).toEqual(['c']);
    expect(service.trust('1211', '1212')).toEqual({ kind: 'keyChanged', safetyNumber: 'b' });
    await service.send('hi', '1212', '1211');
    expect(only(store).failureReason).toBe('keyChangePending');
    expect(backend.sent).toHaveLength(0);
    await service.acceptKeyChange('1211', '1212');
    expect(backend.accepted).toEqual(['c', 'b']);
    expect(service.trust('1211', '1212')).toEqual({ kind: 'trusted', safetyNumber: 'b' });
  });

  it('anAcceptThatThrowsInvalidArgumentGoesBackToTheTrustHeldBeforeAndSaysWhy', async () => {
    const { backend, service } = rig();
    service.handle({ type: 'trusted', user: '1211', peer: '1212', safetyNumber: 'n0' });
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    expect(service.keyChangeFailure('1211', '1212')).toBeNull();
    backend.decisionError = new PhoneException('invalidArgument');
    await service.acceptKeyChange('1211', '1212');
    expect(service.trust('1211', '1212')).toEqual({ kind: 'trusted', safetyNumber: 'n0' });
    expect(service.keyChangeFailure('1211', '1212')).toBe('invalidArgument');
    backend.decisionError = null;
    await service.send('hi', '1212', '1211');
    expect(backend.sent.map((s) => s.text)).toEqual(['hi']);
  });

  it('aRefusedDecisionDropsOnlyThatChangeAndTheOtherStaysPendingAndBlocksSends', async () => {
    const { backend, store, service } = rig();
    service.handle({ type: 'trusted', user: '1211', peer: '1212', safetyNumber: 'n0' });
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'b' });
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'c' });
    backend.decisionError = new PhoneException('invalidArgument');
    await service.acceptKeyChange('1211', '1212'); // c is refused
    expect(service.pendingKeyChanges('1211', '1212')).toEqual(['b']);
    expect(service.trust('1211', '1212')).toEqual({ kind: 'keyChanged', safetyNumber: 'b' });
    expect(service.keyChangeFailure('1211', '1212')).toBe('invalidArgument');
    await service.send('hi', '1212', '1211');
    expect(only(store).failureReason).toBe('keyChangePending');
    expect(backend.sent).toHaveLength(0);
  });

  it('aDecisionThatFailsOtherwiseThrowsAndKeepsTheChangePending', async () => {
    const { backend, service } = rig();
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    backend.decisionError = new PhoneException('stopped');
    await expect(service.acceptKeyChange('1211', '1212')).rejects.toBeInstanceOf(PhoneException);
    expect(service.pendingKeyChanges('1211', '1212')).toEqual(['n1']);
    expect(service.keyChangeFailure('1211', '1212')).toBeNull();
  });

  it('forgettingAnAccountDropsItsTrustAndItsEarlyDeliveries', async () => {
    const { backend, store, service } = rig();
    service.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    service.handle({ type: 'trusted', user: '1211', peer: '1213', safetyNumber: 'n0' });
    service.handle({ type: 'delivered', user: '1211', id: 'p/7' });
    service.forget('1211');
    expect(service.trust('1211', '1212')).toEqual({ kind: 'unknown' });
    expect(service.pendingKeyChanges('1211', '1212')).toEqual([]);
    expect(service.trust('1211', '1213')).toEqual({ kind: 'unknown' });
    backend.outcomes = [{ id: 'p/7' }];
    await service.send('hi', '1212', '1211');
    expect(deliveryState(only(store))).toBe('sent');
  });
  // New (spec story 18): the outcome of a send that was in flight when the app quit is never heard.
  it('messagesStillSendingAtLaunchBecomeFailedBecauseTheAppQuitBeforeTheOutcome', () => {
    const { store, service } = rig();
    const a = store.addChat({ accountUser: '1211', peer: '1212' });
    const b = store.addChat({ accountUser: '1213', peer: '1214' });
    const add = (chatId: number, text: string, state: 'sending' | 'sent' | 'delivered') =>
      store.addMessage(chatId, newMessage({ outgoing: true, text, date: 0, state }));
    add(a.id, 'in flight', 'sending');
    add(a.id, 'went', 'sent');
    add(b.id, 'also in flight', 'sending');
    add(b.id, 'arrived', 'delivered');
    let told = 0;
    service.subscribe(() => told++);
    service.failInterruptedSends();
    const all = [...store.messages(a.id), ...store.messages(b.id)];
    const state = (text: string) => all.find((m) => m.text === text)!;
    expect(deliveryState(state('in flight'))).toBe('failed');
    expect(state('in flight').failureReason).toBe('appQuit');
    expect(deliveryState(state('also in flight'))).toBe('failed');
    expect(deliveryState(state('went'))).toBe('sent');
    expect(state('went').failureReason).toBeNull();
    expect(deliveryState(state('arrived'))).toBe('delivered');
    expect(told).toBeGreaterThan(0);
  });
});
