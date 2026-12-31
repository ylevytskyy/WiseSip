// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/AccountServiceTests.swift (case names kept).
// The key and the state file are wisesip-expo's native store: the six state cases (marked "state") keep their app half
// here, with the native outcomes scripted in FakeAccounts (a new identity, `stateUnreadable`, a refused start, the
// `stateSaveFailed` event); their storage half is the native store tests (plan 2.2, 2.3).
import { PhoneException } from 'wisesip-expo/src/types';

import {
  AccountService,
  AccountServiceError,
  type CAFiles,
  saveErrorText,
} from '../accountService';
import { ChatService } from '../chatService';
import { MemoryChatStore } from '../memoryStore';
import { type AccountProfile, type ChatStore, deliveryState, newMessage } from '../models';
import { MemorySecrets, type Secrets } from '../secrets';
import { setLanguage } from '../../l10n/strings';
import { FakeAccounts } from './fakes/fakeAccounts';
import { FakeChatBackend } from './fakes/fakeChatBackend';

const NAMESPACE = 'org.wisesip.messenger.expo';

class FakeCAFiles implements CAFiles {
  files = new Set<string>();
  path(name: string): string {
    return `/data/ca/${name}`;
  }
  async remove(name: string): Promise<void> {
    this.files.delete(name);
  }
}

interface Rig {
  fake: FakeAccounts;
  secrets: Secrets;
  store: ChatStore;
  service: AccountService;
}

function rig(options: {
  secrets?: Secrets;
  store?: ChatStore;
  caFiles?: CAFiles;
  accountRemoved?: (user: string) => void;
  failInterruptedSends?: () => void;
} = {}): Rig {
  const fake = new FakeAccounts();
  const secrets = options.secrets ?? new MemorySecrets();
  const store = options.store ?? new MemoryChatStore();
  const service = new AccountService(fake, secrets, store, {
    namespace: NAMESPACE,
    caFiles: options.caFiles,
    accountRemoved: options.accountRemoved,
    failInterruptedSends: options.failInterruptedSends,
  });
  return { fake, secrets, store, service };
}

const newProfile = (user: string, domain: string): AccountProfile => AccountService.newProfile(user, domain);
const stored = (store: ChatStore, user: string): AccountProfile | undefined => store.profiles().find((p) => p.user === user);
const failed = (reason: string) => ({ kind: 'failed' as const, reason });

afterEach(() => setLanguage('en'));

describe('AccountService', () => {
  it('starts an account with the encryption of the run, and again when it changed', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'pw');
    r.service.mediaEncryption = 'required';
    r.service.keyExchange = 'dtls';
    await r.service.save(profile, 'pw', { editing: true });
    expect(r.fake.added.map((a) => [a.account.mediaEncryption, a.account.keyExchange])).toEqual([[undefined, undefined], ['required', 'dtls']]);
  });

  it('starts an account that follows network changes when the run says so, and again when that changed', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'pw');
    r.service.followsNetworkChanges = true;
    await r.service.save(profile, 'pw', { editing: true });
    await r.service.save(profile, 'pw', { editing: true });
    expect(r.fake.added.map((a) => a.account.followsNetworkChanges)).toEqual([undefined, true]);
  });

  it('starts an account with the ICE of the run, and again when the servers changed', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'pw');
    const turn = (password: string) => [{ kind: 'turnUdp' as const, host: '192.0.2.7', port: 3478, user: 'anna', password }];
    r.service.ice = 'relayOnly';
    r.service.iceServers = turn('first');
    await r.service.save(profile, 'pw', { editing: true });
    r.service.iceServers = turn('first');
    await r.service.save(profile, 'pw', { editing: true });
    r.service.iceServers = turn('second');
    await r.service.save(profile, 'pw', { editing: true });
    expect(r.fake.added.map((a) => [a.account.ice, a.account.iceServers])).toEqual([
      [undefined, undefined], ['relayOnly', turn('first')], ['relayOnly', turn('second')],
    ]);
  });

  // 1
  it('aNewProfileDefaultsToTLSOn5061WithRegistersOnAndItsPasswordGoesToTheSecretStoreOnly', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    expect(profile.transportRaw).toBe('tls');
    expect(profile.port).toBe(5061);
    expect(profile.registers).toBe(true);
    await r.service.save(profile, 'test1211');

    expect(await r.secrets.password('1211')).toBe('test1211');
    expect(r.store.profiles()).toHaveLength(1);
    expect(JSON.stringify(r.store.profiles())).not.toContain('test1211');

    expect(r.fake.added).toHaveLength(1);
    const added = r.fake.added[0];
    expect(added.account).toEqual({
      user: '1211',
      password: 'test1211',
      domain: '127.0.0.1',
      port: 5061,
      transport: 'tls',
      outboundProxy: null,
    });
    expect(added.namespace).toBe(NAMESPACE);
  });

  it('editingTheDomainOfASavedProfileRemovesAndAddsTheAccountAgain', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'test1211');
    profile.domain = 'pbx.example';
    await r.service.save(profile, 'test1211', { editing: true });
    expect(r.fake.log).toEqual(['add:1211@127.0.0.1', 'remove:1211', 'add:1211@pbx.example']);
    expect(r.store.profiles()).toHaveLength(1);
  });

  // state: the native store dropped a state file it had no key for
  it('aStateFileWithoutItsKeyIsDroppedAndTheAccountStartsWithANewIdentityAndANotice', async () => {
    const r = rig();
    r.fake.addOutcomes = [{ newIdentity: true }];
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(r.fake.added).toHaveLength(1);
    expect(r.service.notice('1211')).toBe('newIdentity');
    expect(r.service.status('1211')).toEqual({ kind: 'registering' });
  });

  // state: the native store could not write the state, stopped the account and reported `stateSaveFailed`
  it('aFailedStateSaveStopsTheAccountWithAnError', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    r.fake.added[0].stateSaveFailed();
    await flush();
    expect(r.fake.removed).toEqual(['1211']);
    expect(r.service.status('1211')).toEqual(failed(AccountService.stateSaveFailed));
  });

  // state: the native store deleted the file, so the relaunch is a new identity and no notice (the file is gone)
  it('aFailedSaveDeletesTheStateSoTheNextLaunchStartsAsANewIdentityAndTheFailureTextSaysSo', async () => {
    const first = rig();
    await first.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    first.fake.added[0].stateSaveFailed();
    await flush();
    expect(first.fake.removed).toEqual(['1211']);
    expect(first.service.status('1211')).toEqual(failed('stateSaveFailed'));

    const second = rig({ secrets: first.secrets });
    second.fake.addOutcomes = [{ newIdentity: false }];
    await second.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(second.fake.added).toHaveLength(1);
    expect(second.service.notice('1211')).toBeNull();
  });

  // state
  it('aStateFileThatCannotBeReadStopsTheAccountAndIsNeitherDeletedNorOverwritten', async () => {
    const r = rig();
    r.fake.addOutcomes = [{ error: new PhoneException('stateUnreadable') }];
    await expect(r.service.save(newProfile('1211', '127.0.0.1'), 'test1211')).rejects.toEqual(
      new AccountServiceError('stateFileUnreadable', '1211'),
    );
    expect(r.fake.added).toHaveLength(0);
    expect(r.fake.forgotten).toHaveLength(0);
    expect(r.service.status('1211')).toEqual(failed(AccountService.stateUnreadable));
    expect(r.service.notice('1211')).toBeNull();
  });

  // state
  it('anUnreadableStateFileWithoutItsKeyStartsAsANewIdentityOnceTheFileCanBeRead', async () => {
    const r = rig();
    r.fake.addOutcomes = [{ error: new PhoneException('stateUnreadable') }, { newIdentity: true }];
    const profile = newProfile('1211', '127.0.0.1');
    await expect(r.service.save(profile, 'test1211')).rejects.toBeInstanceOf(AccountServiceError);

    await r.service.setRegisters(true, '1211');

    expect(r.fake.added).toHaveLength(1);
    expect(r.service.notice('1211')).toBe('newIdentity');
  });

  // state: the native store keeps refusing while the lagging file cannot be deleted
  it('whenTheDeleteFailsTooTheAccountStaysStoppedUntilTheFileCanBeWritten', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    r.fake.added[0].stateSaveFailed();
    await flush();
    expect(r.fake.removed).toEqual(['1211']);

    r.fake.addOutcomes = [{ error: new PhoneException('stateFileLocked') }];
    await expect(r.service.setRegisters(true, '1211')).rejects.toEqual(new AccountServiceError('stateFileLocked', '1211'));
    expect(r.fake.added).toHaveLength(1);
    expect(r.service.status('1211')).toEqual(failed(AccountService.stateSaveFailed));

    await r.service.setRegisters(true, '1211');
    expect(r.fake.added).toHaveLength(2);
    expect(r.service.status('1211')).toEqual({ kind: 'registering' });
  });

  it('anAccountThatNeverSavedAStateStartsAgainWithoutANotice', async () => {
    const first = rig();
    await first.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(first.fake.added).toHaveLength(1);
    const second = rig({ secrets: first.secrets });
    await second.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(second.fake.added).toHaveLength(1);
    expect(second.service.notice('1211')).toBeNull();
  });

  it('anEarlyDeliveryOfARemovedAccountMarksNothingWhenTheUserIsAddedAgain', async () => {
    const store = new MemoryChatStore();
    const backend = new FakeChatBackend();
    const chat = new ChatService(backend, store);
    const r = rig({ store, accountRemoved: (user) => chat.forget(user) });
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    chat.handle({ type: 'delivered', user: '1211', id: 'p/5' }); // the receipt came before the send returned its id
    chat.handle({ type: 'keyChanged', user: '1211', peer: '1212', safetyNumber: 'n1' });
    await r.service.remove('1211');

    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(chat.trust('1211', '1212')).toEqual({ kind: 'unknown' });
    backend.outcomes = [{ id: 'p/5' }];
    await chat.send('hi', '1212', '1211');
    const message = store.messages(store.chat('1211', '1212')!.id)[0];
    expect(deliveryState(message)).toBe('sent');
  });

  it('aBrandNewAccountStartsWithoutANotice', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(r.fake.added).toHaveLength(1);
    expect(r.service.notice('1211')).toBeNull();
  });

  it('dismissingTheNoticeClearsIt', async () => {
    const r = rig();
    r.fake.addOutcomes = [{ newIdentity: true }];
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(r.service.notice('1211')).toBe('newIdentity');
    r.service.dismissNotice('1211');
    expect(r.service.notice('1211')).toBeNull();
  });

  // 2
  it('switchingRegistersOffRemovesTheAccountAndKeepsTheProfileOnAddsItWithTheNewestState', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    await r.service.setRegisters(false, '1211');
    expect(r.fake.removed).toEqual(['1211']);
    expect(r.store.profiles()).toHaveLength(1);
    expect(stored(r.store, '1211')?.registers).toBe(false);
    await r.service.setRegisters(true, '1211');
    expect(stored(r.store, '1211')?.registers).toBe(true);
    expect(r.fake.added).toHaveLength(2);
    expect(r.fake.added[1].namespace).toBe(NAMESPACE); // the native store loads the newest state
  });

  it('switchingRegistersOffInTheEditorStopsARunningAccount', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'test1211');
    profile.registers = false;
    await r.service.save(profile, 'test1211', { editing: true });
    expect(r.fake.log).toEqual(['add:1211@127.0.0.1', 'remove:1211']);
    expect(r.service.status('1211')).toEqual({ kind: 'stopped' });
    // Saving it again while it is stopped asks nothing of the SDK.
    await r.service.save(profile, 'test1211', { editing: true });
    expect(r.fake.log).toEqual(['add:1211@127.0.0.1', 'remove:1211']);
  });

  it('aSecondRestoreAtLaunchDoesNothingAndALaterSendingMessageStaysSending', async () => {
    const store = new MemoryChatStore();
    const chat = new ChatService(new FakeChatBackend(), store);
    const r = rig({ store, failInterruptedSends: () => chat.failInterruptedSends() });
    store.saveProfile(newProfile('1211', '127.0.0.1'));
    await r.secrets.setPassword('test1211', '1211');
    await r.service.restoreAtLaunch();
    const target = store.addChat({ accountUser: '1211', peer: '1212' });
    const sending = store.addMessage(target.id, newMessage({ outgoing: true, text: 'a', date: 1, state: 'sending' }));

    await r.service.restoreAtLaunch();
    expect(r.fake.added).toHaveLength(1);
    expect(deliveryState(store.messages(target.id).find((m) => m.id === sending.id)!)).toBe('sending');
  });

  it('restoreAtLaunchSkipsAnAccountThatAlreadyRuns', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    expect(r.fake.added).toHaveLength(1);
    await r.service.restoreAtLaunch();
    expect(r.fake.added).toHaveLength(1);
  });

  it('aNewProfileWithAnExistingUserIsRefusedOnAnyDomainAndTheFirstKeepsItsSecrets', async () => {
    const r = rig();
    const first = newProfile('1211', '127.0.0.1');
    await r.service.save(first, 'test1211');
    const second = newProfile('1211', 'pbx.example');
    await expect(r.service.save(second, 'other')).rejects.toEqual(new AccountServiceError('duplicateUser', '1211'));
    expect(await r.secrets.password('1211')).toBe('test1211');
    expect(r.store.profiles()).toHaveLength(1);
    expect(r.fake.added).toHaveLength(1);
    // The profile itself can still be edited.
    first.domain = 'pbx.example';
    await r.service.save(first, 'test1211', { editing: true });
    expect(r.store.profiles()[0].domain).toBe('pbx.example');
  });

  it('removingAProfileDeletesItsChatsMessagesCallsAndCAFileAndLeavesAnotherAccountsDataAlone', async () => {
    const caFiles = new FakeCAFiles();
    const r = rig({ caFiles });
    const mine = { ...newProfile('1211', '127.0.0.1'), caFileName: 'mine.pem' };
    const other = { ...newProfile('1212', '127.0.0.1'), caFileName: 'other.pem' };
    await r.service.save(mine, 'a');
    await r.service.save(other, 'b');
    expect(r.fake.added[0].account.caFile).toBe('/data/ca/mine.pem');
    caFiles.files = new Set(['mine.pem', 'other.pem']);
    const myChat = r.store.addChat({ accountUser: '1211', peer: '1213' });
    r.store.addMessage(myChat.id, newMessage({ outgoing: true, text: 'x', date: 1, state: 'sent' }));
    const otherChat = r.store.addChat({ accountUser: '1212', peer: '1213' });
    r.store.addMessage(otherChat.id, newMessage({ outgoing: true, text: 'y', date: 1, state: 'sent' }));
    for (const accountUser of ['1211', '1212'])
      r.store.addCall({ accountUser, peer: '1213', direction: 'incoming', video: false, start: 1, duration: 1 });

    await r.service.remove('1211');
    expect(r.store.chats('').map((c) => c.accountUser)).toEqual(['1212']);
    expect(r.store.messages(otherChat.id).map((m) => m.text)).toEqual(['y']);
    expect(r.store.messages(myChat.id)).toEqual([]);
    expect(r.store.calls().map((c) => c.accountUser)).toEqual(['1212']);
    expect([...caFiles.files]).toEqual(['other.pem']);
    expect(r.store.profiles().map((p) => p.user)).toEqual(['1212']);
  });

  it('ifDeletingTheSecretsFailsTheProfileAndItsDataStayForARetry', async () => {
    class FailingSecrets extends MemorySecrets {
      failRemove = true;
      override async removeAll(user: string): Promise<void> {
        if (this.failRemove) throw new Error('Boom');
        await super.removeAll(user);
      }
    }
    const secrets = new FailingSecrets();
    const r = rig({ secrets });
    await r.service.save(newProfile('1211', '127.0.0.1'), 'a');
    r.store.addChat({ accountUser: '1211', peer: '1213' });

    await expect(r.service.remove('1211')).rejects.toThrow('Boom');
    expect(r.store.profiles()).toHaveLength(1);
    expect(r.store.chats('')).toHaveLength(1);
    secrets.failRemove = false;
    await r.service.remove('1211');
    expect(r.store.profiles()).toHaveLength(0);
    expect(r.store.chats('')).toHaveLength(0);
  });

  it('theAccountIsRemovedFromTheSDKBeforeTheProfileAndItsSecretsAreDeleted', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    let storedWhenStopped: number | null = null;
    let passwordWhenStopped: Promise<string | null> | null = null;
    r.fake.duringRemove = () => {
      storedWhenStopped = r.store.profiles().length;
      passwordWhenStopped = r.secrets.password('1211');
    };
    await r.service.remove('1211');
    expect(storedWhenStopped).toBe(1);
    expect(await passwordWhenStopped).toBe('test1211');
    expect(r.fake.removed).toEqual(['1211']);
  });

  it('aSecondRemoveOfAUserBeingRemovedDoesNothing', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    let passwordAfterSecond: string | null = null;
    r.fake.suspendRemove = async () => {
      await r.service.remove('1211');
      passwordAfterSecond = await r.secrets.password('1211');
    };
    await r.service.remove('1211');
    expect(r.fake.removed).toEqual(['1211']);
    expect(passwordAfterSecond).toBe('test1211');
    expect(r.store.profiles()).toHaveLength(0);
  });

  it('removingAProfileRemovesTheAccountFirstThenProfilePasswordKeyAndStateFile', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'test1211');
    let passwordWhenRemoved: Promise<string | null> | null = null;
    let forgottenWhenRemoved = -1;
    r.fake.duringRemove = () => {
      passwordWhenRemoved = r.secrets.password('1211');
      forgottenWhenRemoved = r.fake.forgotten.length;
    };
    await r.service.remove('1211');
    expect(r.fake.removed).toEqual(['1211']);
    expect(await passwordWhenRemoved).toBe('test1211');
    expect(forgottenWhenRemoved).toBe(0);
    expect(r.store.profiles()).toHaveLength(0);
    expect(await r.secrets.password('1211')).toBeNull();
    // The key and the state file go with the native store's forget, after the account stopped.
    expect(r.fake.forgotten).toEqual([{ namespace: NAMESPACE, user: '1211' }]);
    expect(r.fake.log).toEqual(['add:1211@127.0.0.1', 'remove:1211', 'forget:1211']);
  });

  it('restoreAtLaunchAddsEveryProfileThatRegistersAndFailsTheMessagesLeftSending', async () => {
    const store = new MemoryChatStore();
    const chat = new ChatService(new FakeChatBackend(), store);
    const r = rig({ store, failInterruptedSends: () => chat.failInterruptedSends() });
    store.saveProfile(newProfile('1211', '127.0.0.1'));
    store.saveProfile({ ...newProfile('1212', '127.0.0.1'), registers: false });
    await r.secrets.setPassword('test1211', '1211');
    await r.secrets.setPassword('test1212', '1212');
    const target = store.addChat({ accountUser: '1211', peer: '1212' });
    store.addMessage(target.id, newMessage({ outgoing: true, text: 'a', date: 1, state: 'sending' }));
    store.addMessage(target.id, newMessage({ outgoing: true, text: 'b', date: 2, state: 'sent' }));

    await r.service.restoreAtLaunch();
    expect(r.fake.added.map((a) => a.account.user)).toEqual(['1211']);
    expect(r.fake.added[0].account.password).toBe('test1211');
    const [sending, sent] = store.messages(target.id);
    expect(deliveryState(sending)).toBe('failed');
    expect(sending.failureReason).toBe('appQuit');
    expect(deliveryState(sent)).toBe('sent');
    expect(sent.failureReason).toBeNull();
  });

  it('registrationEventsSetTheStatusAndAFailedAddIsAFailedStatus', async () => {
    const r = rig();
    expect(r.service.status('1211')).toEqual({ kind: 'stopped' });
    r.service.handle({ type: 'registration', user: '1211', state: { kind: 'registered' } });
    expect(r.service.status('1211')).toEqual({ kind: 'registered' });
    r.service.handle({ type: 'registration', user: '1212', state: failed('403') });
    expect(r.service.status('1212')).toEqual(failed('403'));
    expect(r.service.status('1211')).toEqual({ kind: 'registered' });

    const boom = new Error('Boom');
    r.fake.addError = boom;
    await expect(r.service.save(newProfile('1213', '127.0.0.1'), 'x')).rejects.toBe(boom);
    expect(r.service.status('1213').kind).toBe('failed');
  });

  // new (Swift debt): Registers switched off in the editor after a failed start shows Stopped, not the old failure
  it('savingWithRegistersOffAfterAFailedStartLeavesStopped', async () => {
    const r = rig();
    r.fake.addOutcomes = [{ error: new PhoneException('invalidArgument') }];
    const profile = newProfile('1211', '127.0.0.1');
    await expect(r.service.save(profile, 'test1211')).rejects.toBeInstanceOf(PhoneException);
    expect(r.service.status('1211')).toEqual(failed('invalidArgument'));
    profile.registers = false;
    await r.service.save(profile, 'test1211', { editing: true });
    expect(r.service.status('1211')).toEqual({ kind: 'stopped' });
    expect(r.fake.removed).toEqual([]);
  });

  // new (Swift debt): the editor shows the duplicate user in the current language
  it('theEditorShowsTheRefusedDuplicateUserInTheCurrentLanguage', async () => {
    const r = rig();
    await r.service.save(newProfile('1211', '127.0.0.1'), 'a');
    const error = await r.service.save(newProfile('1211', 'pbx.example'), 'b').catch((e: unknown) => e);
    expect(saveErrorText(error)).toBe('An account with this user already exists.');
    setLanguage('uk');
    expect(saveErrorText(error)).toBe('Обліковий запис із таким користувачем уже існує.');
  });

  // new: a profile without a password at launch is a failed status, and nothing is added
  it('restoreAtLaunchFailsAProfileWithoutAPassword', async () => {
    const r = rig();
    r.store.saveProfile(newProfile('1211', '127.0.0.1'));
    await r.service.restoreAtLaunch();
    expect(r.fake.added).toHaveLength(0);
    expect(r.service.status('1211')).toEqual(failed(AccountService.noPassword));
  });

  // new: a stateSaveFailed of an account that was restarted since is not the running one's
  it('aLateStateSaveFailedOfAnEarlierStartTouchesNothing', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'test1211');
    const earlier = r.fake.added[0];
    profile.domain = 'pbx.example';
    await r.service.save(profile, 'test1211', { editing: true });
    earlier.stateSaveFailed();
    await flush();
    expect(r.fake.removed).toEqual(['1211']); // only the edit's
    expect(r.service.status('1211')).toEqual({ kind: 'registering' });
  });

  // new: an edit that changes nothing the SDK sees (the profile name) leaves the running account alone
  it('savingARunningProfileWithTheSameSettingsAsksNothingOfTheSDK', async () => {
    const r = rig();
    const profile = newProfile('1211', '127.0.0.1');
    await r.service.save(profile, 'test1211');
    await r.service.save({ ...profile, profileName: 'Me' }, 'test1211', { editing: true });
    expect(r.fake.log).toEqual(['add:1211@127.0.0.1']);
    await r.service.save(profile, 'changed', { editing: true });
    expect(r.fake.log).toEqual(['add:1211@127.0.0.1', 'remove:1211', 'add:1211@127.0.0.1']);
  });

  // new: Swift's comment, "a CA file another profile still names stays"
  it('aCAFileAnotherProfileStillNamesStaysWhenOneIsRemoved', async () => {
    const caFiles = new FakeCAFiles();
    const r = rig({ caFiles });
    await r.service.save({ ...newProfile('1211', '127.0.0.1'), caFileName: 'ca.pem' }, 'a');
    await r.service.save({ ...newProfile('1212', '127.0.0.1'), caFileName: 'ca.pem' }, 'b');
    caFiles.files = new Set(['ca.pem']);
    await r.service.remove('1211');
    expect([...caFiles.files]).toEqual(['ca.pem']);
    await r.service.remove('1212');
    expect([...caFiles.files]).toEqual([]);
  });

  // new: views redraw on every change
  it('aSubscriberHearsEveryChange', async () => {
    const r = rig();
    let calls = 0;
    const stop = r.service.subscribe(() => calls++);
    r.service.handle({ type: 'registration', user: '1211', state: { kind: 'registered' } });
    expect(calls).toBe(1);
    stop();
    r.service.handle({ type: 'registration', user: '1211', state: { kind: 'registering' } });
    expect(calls).toBe(1);
  });
});

/** Lets the work a native callback started run to its end. */
async function flush(): Promise<void> {
  for (let i = 0; i < 10; i++) await Promise.resolve();
}
