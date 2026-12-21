// Port of platforms/swift/Examples/Messenger/Sources/MessengerKit/AppModel.swift: the composition of the app (the store,
// the live accounts over a phone, the services) and the one loop over the phone's events.
import type { MediaMode } from 'wisesip-expo/src/types';

import { type Appearance, AppearanceStore } from '../kit/accountForm';
import { AccountService, type CAFiles } from '../kit/accountService';
import type { AppEvent } from '../kit/appEvent';
import { type After, CallCenter } from '../kit/callCenter';
import type { PickedFile } from '../kit/caImport';
import { ChatService } from '../kit/chatService';
import type { ChatStore } from '../kit/models';
import type { Secrets } from '../kit/secrets';
import { LiveAccounts, type MessengerPhone } from '../live/liveAccounts';
import { LiveCalls } from '../live/liveCalls';

export interface AppModelOptions {
  /** Where the app keeps its data (the CA files' directory lives in it); the model only names it. */
  dataDirectory: string;
  /** The native module (`WiseSipExpo` from `wisesip-expo`) on iOS and Android, a `SimulatedPhone` on the web and in Jest. */
  phone: MessengerPhone;
  media: MediaMode;
  /** `openChatStore()` (SQLite on iOS and Android, memory on the web). */
  store: ChatStore;
  secrets: Secrets;
  /** The native E2E store's namespace: `secureStoreService(launchOptions)`. */
  namespace: string;
  /** Where the profiles' CA files are (`CADirectory`); absent: no profile has one. With `import`, the editor can add one. */
  caFiles?: CAFiles & { import?(source: PickedFile): Promise<string> };
  /** Milliseconds since 1970 (default `Date.now`). */
  now?: () => number;
  /** The call centre's timer for the ended-call hold (default `setTimeout`). */
  after?: After;
  /** Where the Settings appearance choice is kept (absent: it lasts for this run only). */
  appearanceStore?: AppearanceStore;
  /** The launch's appearance: in force for this run, not stored (Swift's argument domain over `@AppStorage`). */
  appearance?: Appearance;
}

export class AppModel {
  readonly dataDirectory: string;
  readonly store: ChatStore;
  readonly backend: LiveAccounts;
  readonly chat: ChatService;
  readonly accounts: AccountService;
  /** The calls of the phone, for the call screens (`calls.call(id)`: the `CallInfo` of a `CallHandleID`). */
  readonly calls: LiveCalls;
  readonly callCenter: CallCenter;
  /** Told of each event after the three services handled it (the automation prints its lines from it). */
  eventObserver: ((event: AppEvent) => void) | null = null;
  /** Told when a screen the automation waits for appears (`incoming-call`), by that screen. */
  screenObserver: ((screen: string) => void) | null = null;

  /** The appearance in force (Settings' System, Light, Dark). */
  appearance: Appearance = 'system';
  /** Copies a picked CA file in with the profiles' (the editor's "Choose file…"); its stored name. Null: no CA files here. */
  readonly importCA: ((source: PickedFile) => Promise<string>) | null;
  /** A dial (`dial`, `callBack`) is on its way: the views disable their call buttons, and another dial is ignored. */
  dialing = false;

  private readonly appearanceStore: AppearanceStore | null;
  private readonly listeners = new Set<() => void>();

  private constructor(options: AppModelOptions, backend: LiveAccounts) {
    this.appearanceStore = options.appearanceStore ?? null;
    const caFiles = options.caFiles;
    this.importCA = caFiles?.import ? (source) => caFiles.import!(source) : null;
    this.dataDirectory = options.dataDirectory;
    this.store = options.store;
    this.backend = backend;
    const now = options.now ?? Date.now;
    const chat = new ChatService(backend, options.store, now);
    this.chat = chat;
    this.accounts = new AccountService(backend, options.secrets, options.store, {
      namespace: options.namespace,
      caFiles: options.caFiles,
      accountRemoved: (user) => chat.forget(user),
      failInterruptedSends: () => chat.failInterruptedSends(),
    });
    this.calls = new LiveCalls(backend);
    this.callCenter = new CallCenter(this.calls, options.store, now, options.after);
    // The one reader of the phone's events: the chat service, then the account service, then the call centre.
    backend.run((event) => {
      this.chat.handle(event);
      this.accounts.handle(event);
      this.callCenter.handle(event);
      this.eventObserver?.(event);
    });
  }

  /** Makes the phone's Accounts and the model. Then `accounts.restoreAtLaunch()` starts the saved accounts. */
  static async create(options: AppModelOptions): Promise<AppModel> {
    const backend = await LiveAccounts.create(options.phone, { media: options.media });
    const model = new AppModel(options, backend);
    model.appearance = options.appearance ?? (await options.appearanceStore?.appearance()) ?? 'system';
    return model;
  }

  /** Calls `listener` after every change of the chat, the accounts or the calls (a view redraws). Returns the unsubscribe function. */
  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    const subscriptions = [this.chat.subscribe(listener), this.accounts.subscribe(listener), this.callCenter.subscribe(listener)];
    return () => {
      this.listeners.delete(listener);
      subscriptions.forEach((unsubscribe) => unsubscribe());
    };
  }

  private changed(): void {
    for (const listener of [...this.listeners]) listener();
  }

  /**
   * Dials `peer` from `user` through the call centre, once: while a dial is on its way another one does nothing (two
   * quick taps would pass the centre's busy check both, as Swift's do). Rejects as `CallCenter.call` does.
   */
  async dial(peer: string, user: string, video: boolean): Promise<void> {
    if (this.dialing) return;
    this.dialing = true;
    this.changed();
    try {
      await this.callCenter.call(peer, user, video);
    } finally {
      this.dialing = false;
      this.changed();
    }
  }

  /** "Call back" of a call record: the same account, the same peer, the same kind, through `dial`. */
  callBack(record: { accountUser: string; peer: string; video: boolean }): Promise<void> {
    return this.dial(record.peer, record.accountUser, record.video);
  }

  /** Puts `appearance` in force and stores it. */
  async setAppearance(appearance: Appearance): Promise<void> {
    this.appearance = appearance;
    this.changed();
    await this.appearanceStore?.setAppearance(appearance);
  }

  /** Stops every account and the loop. Await it before the app goes. */
  async stop(): Promise<void> {
    await this.backend.stop();
  }
}
