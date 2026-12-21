import { AccountStore, AccountStoreError, MemoryStorage } from '../kit/accountStore';
import { RegistrationPolicy, type SwitchState } from '../kit/accountPolicy';
import {
  AccountValidationFailure, makeDraft, makePhoneAccount, profileDisplayName, type AccountDraft, type AccountProfile,
} from '../kit/accountProfile';
import { CallBoard } from '../kit/callBoard';
import { CallHistory } from '../kit/callHistory';
import { Peer } from '../kit/peer';
import { StatsHistory, StatsSample } from '../kit/statsHistory';
import { defaultLaunchOptions, type LaunchOptions } from '../kit/launch';
import type { PhoneEvent as KitEvent } from '../kit/phoneEvent';
import { logKind, type LogKind } from '../kit/callHistory';
import { logLine, PhoneStatus, type RegistrationState } from '../kit/phoneStatus';
import { InMemorySecretStore } from '../kit/secrets';
import { systemClock, type Clock } from '../phone/simulated';
import type { IconName } from '../design/icons';
import type { L10nKey } from '../l10n/strings';
import { PhoneException, type Account, type CallId, type CallStats, type PhoneEvent, type PhoneId, type WiseSipPhone } from '../phone/types';
import type { Actions, SaveResult } from '../view/state';
import { AccountSession } from './accountSession';

/** A short notice over the stage; it leaves by itself. The view resolves `key` with the localizer (Swift Toast). */
export interface Toast {
  id: number;
  symbol: IconName;
  key: L10nKey;
  args: string[];
}

/** One line of the event log (Swift LogEntry). */
export interface LogEntry {
  id: number;
  date: Date;
  kind: LogKind;
  text: string;
}

export interface PhoneModelOptions {
  /** The phone the model drives: the simulated one, or the native module. */
  phone: WiseSipPhone;
  /** What the command line (or the address) said; none means a plain launch. */
  launch?: LaunchOptions;
  /** The saved accounts; default: empty and in memory. Ignored (an ephemeral store is made) when the launch gave accounts. */
  store?: AccountStore;
  /** Time and timers: the log's clock times, the toast's 4 s, the stats poll's 1 s. */
  clock?: Clock;
  /**
   * Swift asks AVFoundation for the camera and the microphone before a call starts; here the app says whether it has them.
   * Default: both are granted.
   */
  requestAccess?: (kind: 'audio' | 'video') => Promise<boolean>;
  /**
   * How loud the far end is (0 to 1) while the focus call is active and not held. The phone interface carries no audio, so Swift's
   * measured level has no counterpart; the simulated far end (the web build) says it here. Default 0.
   */
  farEndLevel?: number;
}

const MAX_LOG = 500;

const pad = (n: number) => String(n).padStart(2, '0');

/**
 * The state and rules of the demo window, ported from the Swift PhoneModel (platforms/swift/Examples/WiseSipDemo/Sources/WiseSipDemo/PhoneModel.swift).
 * It drives a WiseSipPhone and tells every change to its subscribers; `toViewState` (viewState.ts) reads it.
 */
export class PhoneModel {
  readonly options: LaunchOptions;
  readonly accountStore: AccountStore;
  readonly clock: Clock;
  readonly phone: WiseSipPhone;

  // Sign-in form: the selected profile, or the CLI account.
  user = '';
  password = '';
  server = '';
  portText = '5060';
  tcp = false;
  outboundProxy = '';

  /** One per switched-on account, in the order they were switched on. */
  sessions: AccountSession[] = [];
  /** The calls of all accounts, one row per account with a call. */
  readonly board = new CallBoard();
  logEntries: LogEntry[] = [];
  /** Accounts switched on whose phone is not made yet (password read, previous Accounts stopping). */
  readonly opening = new Set<PhoneId>();
  dialTarget = '';
  isMuted = false;
  isCameraEnabled = true;
  /** Accounts whose call or answer waits for the camera and microphone permission. */
  readonly startingCalls = new Set<PhoneId>();
  /** The call sends the test pattern and tone, not the camera and microphone. */
  callIsSynthetic = false;
  /** The counters of the focus call at the last poll; null before the first. */
  stats: CallStats | null = null;
  statsHistory = new StatsHistory();
  /** The digits sent as tones in the running call. */
  sentDigits = '';
  /** Accounts whose active call has shown its first picture (the phone has decoded a frame of it). */
  readonly pictures = new Set<PhoneId>();
  /** The Core's report line of the last answered call. */
  lastReport: string | null = null;
  toast: Toast | null = null;
  /** How loud the far end is, 0 to 1. The phone interface carries no audio, so it stays 0. */
  remoteLevel = 0;
  useSyntheticSource: boolean;
  showSidebar = true;
  showInspector = true;
  /** Every finished call of every account, with ids of its own. */
  readonly allCalls = new CallHistory();
  /** The status before any phone, or after the last one went. */
  fallbackStatus = new PhoneStatus();
  /** The form's saved password is still being read; registering now would send, and save, an empty one. */
  isLoadingPassword = false;
  /** The account editor sheet is open (Swift showAccountEditor). */
  showAccountEditor = false;
  /** Bumped by every change; what a view subscribes to. */
  version = 0;

  private listeners = new Set<() => void>();
  private nextLogId = 0;
  private passwordLoadGeneration = 0;
  private accountsMade: Promise<void> | null = null;
  private accountsStopping: Promise<void> | null = null;
  private removals = new Map<PhoneId, Promise<void>>();
  private early: PhoneEvent[] = [];
  /** How often in a row the registration of an account failed, for the wait before the next try; gone once it registers. */
  private failures = new Map<PhoneId, number>();
  private shuttingDown = false;
  /** The call whose stats are polled. */
  private mediaCall: CallId | null = null;
  private poll: unknown = null;
  private nextToastId = 0;
  private autoCallDone = false;
  private readonly farEndLevel: number;
  private readonly requestAccess: (kind: 'audio' | 'video') => Promise<boolean>;
  private toastTimer: unknown = null;
  /** `accounts` was made with the test pattern and tone; set with it. */
  private phoneIsSynthetic = false;
  /** The phones of the preview calls: followed, but neither listed nor logged. */
  private readonly previewKeys = new Set<PhoneId>();

  private constructor(options: PhoneModelOptions, store: AccountStore) {
    this.options = options.launch ?? defaultLaunchOptions();
    this.accountStore = store;
    this.clock = options.clock ?? systemClock;
    this.phone = options.phone;
    this.requestAccess = options.requestAccess ?? (async () => true);
    this.farEndLevel = options.farEndLevel ?? 0;
    this.useSyntheticSource = this.options.synthetic;
  }

  /** Swift `PhoneModel.init(options:)`; asynchronous since the stores are. */
  static async create(options: PhoneModelOptions): Promise<PhoneModel> {
    const launch = options.launch ?? defaultLaunchOptions();
    // CLI account flags make an ephemeral session: its store must not read, migrate or persist the saved profiles and secrets.
    const store =
      launch.isEphemeral
        ? AccountStore.ephemeral()
        : (options.store ?? (await AccountStore.open({ storage: new MemoryStorage(), secrets: new InMemorySecretStore() })));
    const model = new PhoneModel(options, store);
    await model.start();
    return model;
  }

  private async start(): Promise<void> {
    this.phone.subscribe((event) => this.route(event));
    if (this.isEphemeralCLISession) await this.seedCLIAccounts();
    this.loadAccount();
    this.log('WiseSipDemo started');
    // `--auto-register` with no account switched on registers the first one, for this launch only.
    const atLaunch = this.isEphemeralCLISession
      ? this.accountStore.switchedOn
      : this.accountStore.profilesToRegisterAtLaunch(this.options.autoRegister);
    for (const profile of atLaunch) {
      if (!this.accountStore.isDuplicateOfEarlier(profile.id)) this.switchOn(profile);
    }
    this.notify();
  }

  get isEphemeralCLISession(): boolean {
    return this.options.isEphemeral;
  }

  // MARK: Observation

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  notify(): void {
    this.version += 1;
    for (const listener of [...this.listeners]) listener();
  }

  // MARK: Time

  now(): Date {
    return new Date(this.clock.now());
  }

  /** Hours, minutes and seconds, local, two digits each (Swift `PhoneModel.time`). */
  static time(date: Date): string {
    return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}`;
  }

  // MARK: Log

  log(text: string, kind: LogKind = 'info'): void {
    this.logEntries.push({ id: this.nextLogId, date: this.now(), kind, text });
    this.nextLogId += 1;
    if (this.logEntries.length > MAX_LOG) this.logEntries.splice(0, this.logEntries.length - MAX_LOG);
    this.notify();
  }

  // MARK: Account

  /** The CLI accounts, in the order given, in the ephemeral store; switched on only with `--auto-register`. */
  private async seedCLIAccounts(): Promise<void> {
    for (const account of this.options.cliAccounts) {
      const draft = makeDraft({
        user: account.user,
        password: account.password,
        domain: this.options.server ?? '',
        portText: String(this.options.port ?? 5060),
        transport: this.options.tcp ? 'tcp' : 'udp',
        register: this.options.autoRegister,
      });
      try {
        await this.accountStore.save(draft);
      } catch (error) {
        this.log(`account ${account.user} left out: ${describe(error)}`, 'warning');
      }
    }
  }

  /** The saved profile the sign-in form starts from: the first one switched on, else the first. */
  private get formProfile(): AccountProfile | undefined {
    return this.accountStore.switchedOn[0] ?? this.accountStore.profiles[0];
  }

  private loadAccount(): void {
    if (this.isEphemeralCLISession) {
      this.user = this.options.user ?? '';
      this.password = this.options.password ?? '';
      this.server = this.options.server ?? '';
      this.portText = this.options.port !== undefined ? String(this.options.port) : '5060';
      this.tcp = this.options.tcp ?? false;
      this.outboundProxy = '';
      return;
    }
    const profile = this.formProfile;
    this.user = profile?.user ?? '';
    this.password = '';
    this.server = profile?.domain ?? '';
    this.portText = profile ? String(profile.port) : '5060';
    this.tcp = profile?.transport === 'tcp';
    this.outboundProxy = profile?.outboundProxy ?? '';
  }

  // MARK: Registration

  /** Reads the profile's password, then makes its phone. */
  private switchOn(profile: AccountProfile): void {
    const key = keyOf(profile);
    if (this.opening.has(key) || this.sessions.some((s) => s.key === key)) return;
    this.opening.add(key);
    void (async () => {
      const password = (await this.accountStore.password(profile.id).catch(() => null)) ?? '';
      if (!this.opening.has(key)) {
        this.retireAccountsIfUnused();
        return;
      }
      await this.openNow(makePhoneAccount(profile, password), profile.id, profileDisplayName(profile));
    })();
  }

  /** Makes the phone of `account` in the one Accounts (made now if there is none), and follows it. */
  private async openNow(account: Account, profileId: string | null, label: string): Promise<void> {
    const key = keyOf(account);
    this.opening.add(key);
    // The previous Accounts stops first, and a phone of the same account leaves first.
    if (this.accountsStopping) await this.accountsStopping;
    const removal = this.removals.get(key);
    if (removal) await removal;
    if (!this.opening.has(key) || this.shuttingDown || this.sessions.some((s) => s.key === key)) {
      this.opening.delete(key);
      this.retireAccountsIfUnused();
      return;
    }
    await this.makeSession(account, profileId, label);
  }

  private async makeSession(account: Account, profileId: string | null, label: string): Promise<void> {
    const key = keyOf(account);
    try {
      await this.ensureAccounts();
      await this.phone.add(account);
      if (!this.opening.has(key) || this.shuttingDown) {
        // Switched off while the phone was being made.
        await this.phone.remove(key).catch(() => undefined);
        this.opening.delete(key);
        this.retireAccountsIfUnused();
        return;
      }
      const session = new AccountSession(profileId, label, account, () => this.now());
      session.onEvent = (event, s) => this.handle(event, s);
      session.onChange = () => this.refreshBoard();
      this.sessions.push(session);
      // The switches may have been set while there was no phone to tell.
      void this.phone.setMuted(key, this.isMuted).catch(() => undefined);
      void this.phone.setCameraEnabled(key, this.isCameraEnabled).catch(() => undefined);
      this.opening.delete(key);
      if (!this.previewKeys.has(key)) this.log(`registering ${key}:${account.port} over ${account.transport === 'tcp' ? 'TCP' : 'UDP'}`);
      const early = this.early.filter((e) => e.account === key);
      this.early = this.early.filter((e) => e.account !== key);
      for (const event of early) session.receive(event);
    } catch (error) {
      this.opening.delete(key);
      this.fallbackStatus.registration = { kind: 'failed', reason: 'could not start the phone' };
      this.log(`could not start the phone of ${key}: ${errorName(error)}`, 'error');
      this.show('toastCouldNotStartPhone', 'exclamationmark.triangle.fill');
      this.retireAccountsIfUnused();
    }
  }

  private ensureAccounts(): Promise<void> {
    if (!this.accountsMade) {
      const synthetic = this.useSyntheticSource;
      this.accountsMade = this.phone.createAccounts({ media: synthetic ? 'synthetic' : 'automatic', ...(this.options.microphoneToneHz ? { microphoneToneHz: this.options.microphoneToneHz } : {}) }).then(() => {
        this.phoneIsSynthetic = synthetic;
      }).catch((error) => {
        this.accountsMade = null;
        throw error;
      });
    }
    return this.accountsMade;
  }

  /** What the registration policy decides on: the switches, and which accounts have a call. */
  private get switchState(): SwitchState {
    return {
      isEphemeralCLISession: this.isEphemeralCLISession,
      switchedOn: new Set([...this.accountStore.switchedOn.map((p) => p.id), ...this.sessions.flatMap((s) => (s.profileId ? [s.profileId] : []))]),
      withCall: new Set(this.sessions.filter((s) => s.hasCall).flatMap((s) => (s.profileId ? [s.profileId] : []))),
    };
  }

  canModifyProfile(id: string | null): boolean {
    return RegistrationPolicy.canModify(id, this.switchState);
  }

  /**
   * Turns the register switch of a profile on (it registers) or off (it unregisters); an account with a call is not switched
   * off, and the refusal is told.
   */
  async setRegister(on: boolean, id: string): Promise<void> {
    const profile = this.accountStore.profiles.find((p) => p.id === id);
    if (!profile) return;
    const decision = RegistrationPolicy.decide({ kind: 'setRegister', id, on }, this.switchState);
    if (decision.kind === 'refuse') {
      if (decision.reason === 'callInProgress') this.show('accountEditorRegisterBusy', 'phone.fill');
      return;
    }
    if (on && this.accountStore.isDuplicateOfEarlier(id)) {
      this.show('accountDuplicateRefused', 'exclamationmark.triangle.fill');
      return;
    }
    await this.accountStore.setRegister(on, id);
    if (on) this.switchOn(profile);
    else this.switchOff(id);
    this.notify();
  }

  /** What the account of a profile is doing with its registration now. */
  registration(id: string): RegistrationState {
    const session = this.sessions.find((s) => s.profileId === id);
    if (session) return session.status.registration;
    const profile = this.accountStore.profiles.find((p) => p.id === id);
    return profile && this.opening.has(keyOf(profile)) ? { kind: 'registering' } : { kind: 'idle' };
  }

  private switchOff(profileId: string): void {
    const profile = this.accountStore.profiles.find((p) => p.id === profileId);
    if (profile) {
      this.opening.delete(keyOf(profile));
      this.failures.delete(keyOf(profile));
    }
    for (const session of [...this.sessions]) if (session.profileId === profileId) this.close(session);
    this.retireAccountsIfUnused();
  }

  // MARK: Profiles (the account editor)

  /** The saved profile whose user and server the sign-in form shows now. */
  private get profileInForm(): AccountProfile | undefined {
    const user = this.user.trim();
    const domain = this.server.trim();
    return this.accountStore.profiles.find((p) => p.user === user && p.domain === domain);
  }

  private applyProfileFields(profile: AccountProfile, password: string): void {
    this.user = profile.user;
    this.password = password;
    this.server = profile.domain;
    this.portText = String(profile.port);
    this.tcp = profile.transport === 'tcp';
    this.outboundProxy = profile.outboundProxy ?? '';
  }

  private clearAccountFields(): void {
    this.user = '';
    this.password = '';
    this.server = '';
    this.portText = '5060';
    this.tcp = false;
    this.outboundProxy = '';
  }

  /** Fills the sign-in form from a saved profile (its password follows from the secret store). */
  fillForm(id: string): void {
    const profile = this.accountStore.profiles.find((p) => p.id === id);
    if (this.isEphemeralCLISession || !profile) return;
    this.applyProfileFields(profile, '');
    this.loadSavedPassword(profile);
  }

  /**
   * Reads a profile's saved password into the form. A read that a newer read superseded lands silently, and the password goes in
   * only while the form still shows this profile.
   */
  private loadSavedPassword(profile: AccountProfile): void {
    this.passwordLoadGeneration += 1;
    const generation = this.passwordLoadGeneration;
    this.isLoadingPassword = true;
    this.notify();
    void (async () => {
      let saved: string | null = null;
      let failure: unknown = null;
      try {
        saved = await this.accountStore.password(profile.id);
      } catch (error) {
        failure = error;
      }
      if (this.passwordLoadGeneration !== generation) return;
      this.isLoadingPassword = false;
      if (failure !== null) this.log(`keychain read failed: ${describe(failure)}`, 'warning');
      else {
        const current = this.accountStore.profiles.find((p) => p.id === profile.id);
        if (current && this.user === current.user && this.server === current.domain) this.password = saved ?? '';
      }
      this.notify();
    })();
  }

  /** A profile's saved password; empty when there is none or it cannot be read. */
  async loadPassword(id: string): Promise<string> {
    return (await this.accountStore.password(id).catch(() => null)) ?? '';
  }

  /** Saves a draft of the editor; a switched-on profile registers again with what was saved. */
  async saveProfile(draft: AccountDraft): Promise<SaveResult> {
    const decision = RegistrationPolicy.decide({ kind: 'save', id: draft.id }, this.switchState);
    if (decision.kind === 'refuse') return { ok: false, error: { kind: 'refused', reason: decision.reason } };
    const wasInForm = draft.id !== null && this.accountStore.profiles.some((p) => p.id === draft.id && p.user === this.user && p.domain === this.server);
    try {
      const saved = await this.accountStore.save(draft);
      if (wasInForm) this.applyProfileFields(saved, draft.id === saved.id && draft.password === '' ? this.password : draft.password);
      if (decision.followUp === 'reregister') {
        this.switchOff(saved.id);
        if (saved.register) this.switchOn(saved);
      }
      this.notify();
      return { ok: true, profile: saved };
    } catch (error) {
      if (error instanceof AccountValidationFailure) return { ok: false, error: { kind: 'invalid', errors: error.errors } };
      if (error instanceof AccountStoreError) {
        this.show('accountDuplicateRefused', 'exclamationmark.triangle.fill');
        return { ok: false, error: { kind: 'refused', reason: 'duplicateAccount' } };
      }
      this.log(`account save failed: ${describe(error)}`, 'warning');
      return { ok: false, error: { kind: 'storage' } };
    }
  }

  /** Deletes a profile and its password; a switched-on one unregisters first. A profile with a call stays. */
  async deleteProfile(id: string): Promise<void> {
    const decision = RegistrationPolicy.decide({ kind: 'delete', id }, this.switchState);
    if (decision.kind === 'refuse') return;
    const profile = this.accountStore.profiles.find((p) => p.id === id);
    if (decision.followUp === 'unregister') this.switchOff(id);
    const wasInForm = profile !== undefined && profile.user === this.user && profile.domain === this.server;
    try {
      await this.accountStore.delete(id);
    } catch (error) {
      this.log(`account delete failed: ${describe(error)}`, 'warning');
      return;
    }
    if (profile && this.dialFromKey === keyOf(profile)) this.dialFromKey = undefined;
    if (wasInForm) {
      const next = this.formProfile;
      if (next) this.fillForm(next.id);
      else this.clearAccountFields();
    }
    this.notify();
  }

  /** Saves the sign-in form into the profile of its user and server (a new one if none), switched on; null when nothing is saved. */
  private async persistSignInFormToStore(): Promise<AccountProfile | null> {
    // Saved profiles launched with --synthetic keep what they were.
    if (!this.isEphemeralCLISession && this.options.synthetic) return null;
    const existing = this.profileInForm;
    try {
      return await this.accountStore.save(
        makeDraft({
          id: existing?.id ?? null, label: existing?.label ?? '', user: this.user, password: this.password, domain: this.server,
          portText: this.portText, transport: this.tcp ? 'tcp' : 'udp', outboundProxyText: this.outboundProxy, register: true,
        }),
      );
    } catch (error) {
      this.log(`account persist failed: ${describe(error)}`, 'warning');
      return null;
    }
  }

  /** Registers the sign-in form's account, saved into its profile and switched on. */
  async register(): Promise<void> {
    if (!this.canRegister) return;
    const proxy = this.outboundProxy.trim();
    const account: Account = {
      user: this.user.trim(), password: this.password, domain: this.server.trim(), port: Number(this.portText),
      transport: this.tcp ? 'tcp' : 'udp', outboundProxy: proxy === '' ? null : proxy,
    };
    const key = keyOf(account);
    const running = this.sessions.find((s) => s.key === key);
    // An account that registers or is registered stays; one that failed starts again.
    if (running) {
      if (running.status.registration.kind === 'failed' && !running.hasCall) this.close(running);
      else return;
    }
    const saved = await this.persistSignInFormToStore();
    void this.openNow(account, saved?.id ?? null, saved ? profileDisplayName(saved) : account.user);
  }

  /** Switches every account off; one with a call stays, and says so. */
  unregister(): void {
    // A profile still opening has no session to close: its switch goes off here.
    if (!this.isEphemeralCLISession) {
      for (const profile of this.accountStore.switchedOn) {
        if (this.opening.has(keyOf(profile)) && !this.sessions.some((s) => s.profileId === profile.id)) {
          void this.accountStore.setRegister(false, profile.id);
        }
      }
    }
    this.opening.clear();
    for (const session of [...this.sessions]) {
      if (session.hasCall) {
        this.show('accountEditorRegisterBusy', 'phone.fill');
        continue;
      }
      if (session.profileId && !this.isEphemeralCLISession) void this.accountStore.setRegister(false, session.profileId);
      this.close(session);
    }
    this.retireAccountsIfUnused();
  }

  /** Stops following the account and takes its phone out of the Accounts; the last one out stops the Accounts. */
  private close(session: AccountSession): void {
    if (!this.sessions.includes(session)) return;
    session.end();
    this.sessions = this.sessions.filter((s) => s !== session);
    this.failures.delete(session.key);
    this.mergeRecords(session);
    this.fallbackStatus = new PhoneStatus();
    this.log(`unregistering ${session.key}`);
    this.refreshBoard();
    const key = session.key;
    this.removals.set(
      key,
      (async () => {
        await this.phone.remove(key).catch(() => undefined);
        this.removals.delete(key);
        this.retireAccountsIfUnused();
      })(),
    );
  }

  /**
   * Ends the model for good (a JavaScript reload, the app's unmount): every account leaves, the Accounts stops, and nothing new starts.
   * Safe to call again.
   */
  async shutdown(): Promise<void> {
    this.shuttingDown = true;
    this.opening.clear();
    this.endMedia();
    for (const session of [...this.sessions]) this.close(session);
    await Promise.all([...this.removals.values()]);
    await this.accountsStopping;
    await this.accountsMade?.catch(() => undefined);
    this.accountsMade = null;
    const error = await this.phone.stop().catch(() => null);
    if (error) this.log(`the accounts did not stop cleanly: ${error}`, 'warning');
  }

  /** Stops the Accounts when no account uses it or is about to. */
  private retireAccountsIfUnused(): void {
    if (!this.accountsMade || this.sessions.length > 0 || this.opening.size > 0 || this.removals.size > 0) return;
    this.accountsMade = null;
    const previous = this.accountsStopping;
    this.accountsStopping = (async () => {
      await previous;
      const error = await this.phone.stop();
      if (error) this.log(`the accounts did not stop cleanly: ${error}`, 'warning');
    })();
  }

  // MARK: Events

  private route(event: PhoneEvent): void {
    const session = this.sessions.find((s) => s.key === event.account);
    if (session) session.receive(event);
    else if (this.opening.has(event.account)) this.early.push(event);
  }

  private handle(event: KitEvent, session: AccountSession): void {
    if (!this.previewKeys.has(session.key)) this.log(`${session.account.user}: ${logLine(event)}`, logKind(event));
    this.mergeRecords(session);
    switch (event.kind) {
      case 'registered':
        this.failures.delete(session.key);
        this.autoCallOnRegistered(session);
        break;
      case 'registrationFailed':
        // The Core gives a status only when the server refused the user name or password (401, 403, 407): asking again cannot help and
        // may lock the account. Everything else, a server's 5xx too, is tried again.
        if (event.status === null) this.retryLater(session);
        break;
      case 'registrationLost':
        this.retryLater(session);
        break;
      case 'incoming':
        if (this.options.autoAnswer) void this.answer(session.key, true);
        break;
      case 'answered':
        this.lastReport = null;
        break;
      case 'holdFailed':
        this.show('toastRemoteHoldRefused', 'exclamationmark.triangle.fill', [String(event.status)]);
        break;
      case 'stopped':
        this.close(session);
        break;
      case 'ended':
        this.lastReport = event.report;
        break;
      case 'cancelled':
        this.show('toastMissedCall', 'phone.arrow.down.left');
        break;
      default:
        break;
    }
  }

  /**
   * The Core ends a phone whose registration failed or was lost, so the app makes a new one: after 2 s, then twice as long after each
   * failure, 30 s at most. On iOS the first try fails at once while the Local Network permission is not given yet. An account that was
   * switched off, changed or registered again by hand meanwhile has another session, or none: nothing is done then.
   */
  private retryLater(session: AccountSession): void {
    const failures = this.failures.get(session.key) ?? 0;
    this.clock.setTimeout(() => {
      if (this.shuttingDown || !this.sessions.includes(session)) return;
      this.close(session);
      this.failures.set(session.key, failures + 1);
      void this.openNow(session.account, session.profileId, session.label);
      this.notify();
    }, Math.min(2000 * 2 ** failures, 30000));
  }

  /** `--auto-call`: the first dialer account that registers calls the target, 2 s later, for this launch only. */
  private autoCallOnRegistered(session: AccountSession): void {
    const target = this.options.autoCall;
    if (target === undefined || this.autoCallDone || session !== this.dialSession) return;
    this.autoCallDone = true;
    this.dialTarget = target;
    this.clock.setTimeout(() => {
      if (this.sessions.includes(session)) void this.startCall(session, target, true);
    }, 2000);
  }

  show(key: L10nKey, symbol: IconName, args: string[] = []): void {
    this.nextToastId += 1;
    const id = this.nextToastId;
    this.toast = { id, symbol, key, args };
    if (this.toastTimer !== null) this.clock.clearTimeout(this.toastTimer);
    this.toastTimer = this.clock.setTimeout(() => {
      if (this.toast?.id !== id) return;
      this.toast = null;
      this.notify();
    }, 4000);
    this.notify();
  }

  private mergeRecords(session: AccountSession): void {
    const news = session.history.records.filter((r) => r.id > session.mergedThrough);
    if (news.length === 0) return;
    this.allCalls.merge(news);
    session.mergedThrough = Math.max(...news.map((r) => r.id));
  }

  /** Puts each account's call on the board and tells what changed. */
  private refreshBoard(): void {
    for (const row of [...this.board.rows]) {
      if (!this.sessions.some((s) => s.key === row.id)) this.board.set(null, row.id);
    }
    for (const session of this.sessions) this.board.set(session.row, session.key);
    this.syncMedia();
    this.notify();
  }

  // MARK: Media

  /** Shows the stats of the focus call while it is active. */
  private syncMedia(): void {
    const active = new Set(this.board.rows.filter((r) => r.phase === 'active').map((r) => r.id));
    for (const key of [...this.pictures]) if (!active.has(key)) this.pictures.delete(key);
    const focus = this.focusSession?.activeCall;
    this.remoteLevel = focus && !this.isHeld ? this.farEndLevel : 0;
    if ((focus?.id ?? null) === this.mediaCall) return;
    if (focus) this.startMedia(focus.id, focus.hasVideo);
    else this.endMedia();
  }

  private startMedia(call: CallId, hasVideo: boolean): void {
    this.endMedia();
    this.mediaCall = call;
    this.stats = null;
    this.statsHistory.reset();
    this.sentDigits = '';
    if (!hasVideo) this.callIsSynthetic = false;
    this.schedulePoll(call);
  }

  private schedulePoll(call: CallId): void {
    this.poll = this.clock.setTimeout(() => {
      if (this.mediaCall !== call) return;
      this.schedulePoll(call);
      void this.secondTick(call);
    }, 1000);
  }

  private async secondTick(call: CallId): Promise<void> {
    const fetched = await this.phone.stats(call).catch(() => null);
    if (this.mediaCall !== call || this.status.call.kind !== 'active') return;
    this.stats = fetched;
    if (fetched) this.statsHistory.append(StatsSample.fromCallStats(fetched));
    // A picture has arrived on each call whose phone has decoded a frame of it.
    for (const row of this.board.rows.filter((r) => r.phase === 'active')) {
      const id = this.session(row.id)?.activeCall?.id;
      if (!id) continue;
      const own = id === call ? fetched : await this.phone.stats(id).catch(() => null);
      if (own && own.videoFramesDecoded > 0) this.pictures.add(row.id);
    }
    this.notify();
  }

  private endMedia(): void {
    this.mediaCall = null;
    if (this.poll !== null) this.clock.clearTimeout(this.poll);
    this.poll = null;
    this.remoteLevel = 0;
    this.stats = null;
  }

  // MARK: Preview

  /**
   * `WISESIP_DEMO_PREVIEW_TILES` (Swift installPreviewTiles): the stage with `count` calls that no one made, to look at a layout that
   * needs more far ends than a launch has accounts. `install` makes the calls on the phone (SimulatedPhone.installPreviewCalls) once
   * the model follows the phones 1171 to 1174; they are not listed and write no log. The calls were answered 20, 27, 34 and 41 s ago.
   */
  async installPreview(count: number, install: (count: number) => Promise<unknown>): Promise<void> {
    if (!Number.isInteger(count) || count < 2 || count > 4) return;
    const accounts: Account[] = Array.from({ length: count }, (_, index) => ({
      user: '11' + (71 + index), password: '', domain: '127.0.0.1', port: 5070, transport: 'udp', outboundProxy: null,
    }));
    for (const account of accounts) {
      this.previewKeys.add(keyOf(account));
      await this.openNow(account, null, keyOf(account));
    }
    await install(count);
    // Their pictures are fixed (Swift draws one of its own for each), not decoded.
    for (const account of accounts) if (this.session(keyOf(account))?.activeCall?.hasVideo) this.pictures.add(keyOf(account));
    // The model dates a call by its own clock; these were answered earlier.
    accounts.forEach((account, index) => {
      const answered = this.session(keyOf(account))?.history.current;
      if (answered?.answeredAt) answered.answeredAt = new Date(answered.answeredAt.getTime() - (20 + index * 7) * 1000);
    });
    this.notify();
  }

  // MARK: Commands

  /** Calls `dialTarget` from the dialer's account. */
  call(video: boolean): void {
    const session = this.dialSession;
    if (session) void this.startCall(session, this.dialTarget, video);
  }

  async startCall(session: AccountSession, rawTarget: string, video: boolean): Promise<void> {
    const target = rawTarget.replace(/^[ \t]+|[ \t]+$/g, '');
    const key = session.key;
    if (!session.isRegistered || target === '' || session.status.call.kind !== 'idle' || this.startingCalls.has(key)) return;
    this.startingCalls.add(key);
    this.notify();
    await this.checkAccess(video);
    this.startingCalls.delete(key);
    // The permission prompt may have stayed open while the phone stopped or a call arrived.
    if (!this.sessions.includes(session) || session.status.call.kind !== 'idle') {
      this.notify();
      return;
    }
    try {
      await this.phone.startCall(key, target, video);
    } catch (error) {
      this.log(`could not call ${target} from ${key}: ${errorName(error)}`, 'error');
    }
    this.notify();
  }

  /** Before a call starts: what the call sends (Swift also asks for the camera and microphone here). */
  private async checkAccess(video: boolean): Promise<void> {
    this.callIsSynthetic = this.phoneIsSynthetic;
    if (this.phoneIsSynthetic) return;
    if (!(await this.requestAccess('audio'))) {
      this.log('microphone access denied: sending silence for this call', 'warning');
      this.show('toastNoMicAccess', 'mic.slash.fill');
    }
    if (video && !(await this.requestAccess('video'))) {
      this.log('camera access denied: sending no picture for this call', 'warning');
      this.show('toastNoCameraAccess', 'video.slash.fill');
    }
  }

  /** Calls the far end of an earlier call again. */
  redial(recordId: number): void {
    const record = this.allCalls.records.find((r) => r.id === recordId);
    if (!record) return;
    const peer = new Peer(record.peer);
    this.dialTarget =
      record.direction === 'outgoing' ? record.peer : (peer.address.split('@').filter((p) => p !== '')[0] ?? peer.address);
    this.call(record.video);
  }

  async answer(key: PhoneId, video: boolean): Promise<void> {
    const session = this.session(key);
    if (!session || session.status.call.kind !== 'incoming' || this.startingCalls.has(key)) return;
    this.startingCalls.add(key);
    await this.checkAccess(video);
    this.startingCalls.delete(key);
    // The caller may have given up while the permission prompt was open.
    const call = session.incomingCall;
    if (!this.sessions.includes(session) || session.status.call.kind !== 'incoming' || !call) return;
    try {
      await this.phone.answer(call.id, video);
    } catch (error) {
      this.log(`could not answer on ${key}: ${errorName(error)}`, 'error');
    }
  }

  async decline(key: PhoneId): Promise<void> {
    const session = this.session(key);
    const call = session?.incomingCall;
    if (!session || session.status.call.kind !== 'incoming' || !call) return;
    try {
      await this.phone.decline(call.id);
    } catch (error) {
      this.log(`could not decline on ${key}: ${errorName(error)}`, 'error');
      return;
    }
    session.declined();
    this.mergeRecords(session);
    this.log(`call declined on ${key}`, 'call');
    this.refreshBoard();
  }

  /** Ends or cancels the call of `key`; no key means the call the stage shows. */
  async hangUp(key?: PhoneId): Promise<void> {
    const target = key ?? this.board.focus?.id;
    const session = target === undefined ? undefined : this.session(target);
    if (!session) return;
    session.hangUpRequested();
    const call = session.currentCall;
    if (!call) return;
    try {
      await this.phone.hangUp(call.id);
    } catch (error) {
      this.log(`could not hang up on ${session.key}: ${errorName(error)}`, 'error');
    }
  }

  /** The first ringing call. */
  get ringingKey(): PhoneId | undefined {
    return this.board.rows.find((r) => r.phase === 'incoming')?.id;
  }

  /** The calls the stage shows a tile of, in board order: every active call, once two or more have video. */
  get tileRows() {
    const active = this.board.rows.filter((r) => r.phase === 'active');
    return active.filter((r) => r.video).length >= 2 ? active : [];
  }

  get isCallActive(): boolean {
    return this.board.focus?.phase === 'active';
  }

  get isHeld(): boolean {
    if (this.board.focus?.mode === 'held') return true;
    const call = this.status.call;
    return call.kind === 'active' && call.held;
  }

  /** Holds the focus call, or gives a held one the focus back. */
  toggleHold(): void {
    const row = this.board.focus;
    if (!row || row.phase !== 'active') return;
    if (this.isHeld) void this.resume(row.id);
    else void this.hold(row.id);
  }

  async hold(key: PhoneId): Promise<void> {
    const call = this.session(key)?.activeCall;
    if (!call) return;
    try {
      await this.phone.hold(call.id);
    } catch (error) {
      this.log(`hold refused on ${key}: ${errorName(error)}`, 'error');
      this.show('toastHoldRefused', 'exclamationmark.triangle.fill', [errorName(error)]);
    }
  }

  /** Gives the call the focus: it is heard and spoken to, the others are held. */
  async resume(key: PhoneId): Promise<void> {
    const call = this.session(key)?.activeCall;
    if (!call) return;
    try {
      await this.phone.focus(call.id);
    } catch (error) {
      this.log(`resume refused on ${key}: ${errorName(error)}`, 'error');
      this.show('toastHoldRefused', 'exclamationmark.triangle.fill', [errorName(error)]);
    }
  }

  /** Joins every active call into one conference. */
  async merge(): Promise<void> {
    const ids = this.board.mergeable.flatMap((key) => {
      const call = this.session(key)?.activeCall;
      return call ? [call.id] : [];
    });
    if (ids.length < 2) return;
    try {
      await this.phone.merge(ids);
    } catch (error) {
      this.log(`merge refused: ${errorName(error)}`, 'error');
      this.show('callsMergeFailed', 'exclamationmark.triangle.fill', [errorName(error)]);
    }
  }

  /** Takes the call out of the conference: it alone is heard and spoken to. */
  async split(key: PhoneId): Promise<void> {
    const call = this.session(key)?.activeCall;
    if (!call) return;
    try {
      await this.phone.split(call.id);
    } catch (error) {
      this.log(`split refused on ${key}: ${errorName(error)}`, 'error');
      this.show('callsSplitFailed', 'exclamationmark.triangle.fill', [errorName(error)]);
    }
  }

  async sendDigit(digit: string): Promise<void> {
    const row = this.board.focus;
    const call = row?.phase === 'active' ? this.session(row.id)?.activeCall : undefined;
    if (!call) return;
    try {
      await this.phone.sendDtmf(call.id, digit);
    } catch {
      return;
    }
    this.sentDigits += digit;
    this.log(`sent the tone ${digit}`, 'call');
  }

  setMuted(on: boolean): void {
    this.isMuted = on;
    for (const s of this.sessions) void this.phone.setMuted(s.key, on).catch(() => undefined);
    this.notify();
  }

  setCameraEnabled(on: boolean): void {
    this.isCameraEnabled = on;
    for (const s of this.sessions) void this.phone.setCameraEnabled(s.key, on).catch(() => undefined);
    this.notify();
  }

  canCall(): boolean {
    const session = this.dialSession;
    return !!session && session.isRegistered && session.status.call.kind === 'idle' && !this.startingCalls.has(session.key) &&
      this.dialTarget.replace(/^[ \t]+|[ \t]+$/g, '') !== '';
  }

  /** The buttons of the views. */
  readonly actions: Actions = {
    setTarget: (text) => {
      this.dialTarget = text;
      this.notify();
    },
    backspace: () => {
      this.dialTarget = this.dialTarget.slice(0, -1);
      this.notify();
    },
    typeKey: (key) => {
      if (this.isCallActive) void this.sendDigit(key);
      else {
        this.dialTarget += key;
        this.notify();
      }
    },
    call: (video) => this.call(video),
    setDialFrom: (key) => {
      this.dialFromKey = key;
      this.notify();
    },
    setSyntheticSource: (on) => {
      // The switch is disabled while there is a call or an account: the media source is the accounts'.
      if (!this.canChangeSource || !this.isCallIdle) return;
      this.useSyntheticSource = on;
      this.notify();
    },
    answer: (key, video) => void this.answer(key, video),
    decline: (key) => void this.decline(key),
    hangUp: (key) => void this.hangUp(key),
    hold: (key) => void this.hold(key),
    resume: (key) => void this.resume(key),
    toggleHold: () => this.toggleHold(),
    merge: () => void this.merge(),
    split: (key) => void this.split(key),
    toggleMute: () => this.setMuted(!this.isMuted),
    toggleCamera: () => this.setCameraEnabled(!this.isCameraEnabled),
    redial: (id) => this.redial(id),
    toggleSidebar: () => {
      this.showSidebar = !this.showSidebar;
      this.notify();
    },
    toggleInspector: () => {
      this.showInspector = !this.showInspector;
      this.notify();
    },
    clearLog: () => {
      this.logEntries = [];
      this.notify();
    },
    unregister: () => {
      this.unregister();
      this.notify();
    },
    setSignIn: (fields) => {
      if (fields.user !== undefined) this.user = fields.user;
      if (fields.password !== undefined) this.password = fields.password;
      if (fields.server !== undefined) this.server = fields.server;
      if (fields.portText !== undefined) this.portText = fields.portText;
      if (fields.tcp !== undefined) this.tcp = fields.tcp;
      this.notify();
    },
    register: () => void this.register(),
    selectSignInProfile: (id) => {
      this.fillForm(id);
      this.notify();
    },
    cancelRegister: () => {
      this.unregister();
      this.notify();
    },
    openAccountEditor: () => {
      this.showAccountEditor = true;
      this.notify();
    },
    closeAccountEditor: () => {
      this.showAccountEditor = false;
      this.notify();
    },
    setRegister: (id, on) => void this.setRegister(on, id),
    saveProfile: (draft) => this.saveProfile(draft),
    deleteProfile: (id) => this.deleteProfile(id),
    loadPassword: (id) => this.loadPassword(id),
  };

  // MARK: What the views read

  private session(key: PhoneId): AccountSession | undefined {
    return this.sessions.find((s) => s.key === key);
  }

  /** The first account of this user name (Swift `session(user:)`, which the launch script names accounts by). */
  sessionOfUser(user: string): AccountSession | undefined {
    return this.sessions.find((s) => s.account.user === user);
  }

  /** The switched-on accounts in the order of the account list (the order they came up in varies). */
  get listedSessions(): AccountSession[] {
    const profiles = this.accountStore.profiles;
    const sessions = this.sessions.filter((s) => !this.previewKeys.has(s.key));
    const rank = (s: AccountSession) => {
      const i = profiles.findIndex((p) => p.id === s.profileId);
      return i < 0 ? Number.MAX_SAFE_INTEGER : i;
    };
    return sessions.sort((a, b) => rank(a) - rank(b));
  }

  /** The account the dialer calls from: the chosen one's, else the first switched-on one, else the first. */
  get dialSession(): AccountSession | undefined {
    const first = this.accountStore.switchedOn.find((p) => this.sessions.some((s) => s.profileId === p.id));
    const preferred = this.dialFromKey ?? (first ? keyOf(first) : undefined);
    return this.sessions.find((s) => preferred !== undefined && s.key === preferred) ?? this.sessions[0];
  }

  /** The account the dialer calls from, by key; undefined: the first switched-on one. */
  dialFromKey: PhoneId | undefined;

  /** The account of the call the stage shows. */
  get focusSession(): AccountSession | undefined {
    const focus = this.board.focus;
    // A preview call has no phone of its own to the stage (Swift has none behind it): no status, clock or stats.
    return focus && !this.previewKeys.has(focus.id) ? this.session(focus.id) : undefined;
  }

  /** The stage's status: the focus call's account, else the dialer's. */
  get status(): PhoneStatus {
    return (this.focusSession ?? this.dialSession)?.status ?? this.fallbackStatus;
  }

  get isRegistered(): boolean {
    return this.sessions.some((s) => s.isRegistered);
  }

  get isRegistering(): boolean {
    return !this.isRegistered && (this.opening.size > 0 || this.sessions.some((s) => s.status.registration.kind === 'registering'));
  }

  get canRegister(): boolean {
    const port = /^[+]?\d+$/.test(this.portText) ? Number(this.portText) : 0;
    return this.user !== '' && this.server !== '' && port >= 1 && port <= 65535 && !this.isLoadingPassword;
  }

  /** The media source is the accounts': it is changed before they are made. */
  get canChangeSource(): boolean {
    return !this.accountsMade && this.sessions.length === 0 && this.opening.size === 0;
  }

  get isCallIdle(): boolean {
    return this.board.rows.length === 0;
  }
}

/** `user@domain` of an account or profile. */
export function keyOf(account: { user: string; domain: string }): PhoneId {
  return `${account.user}@${account.domain}`;
}

/** What Swift's `\(error)` prints for a PhoneError: the case name. */
function errorName(error: unknown): string {
  return error instanceof PhoneException ? error.error : describe(error);
}

function describe(error: unknown): string {
  if (error instanceof AccountValidationFailure) return error.message;
  return error instanceof Error ? error.message : String(error);
}
