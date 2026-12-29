// Port of platforms/swift/Examples/Messenger/Sources/WiseSipMessenger/Automation/AutomationRunner.swift: drives the app by
// itself from the launch options (the live gate's and the screenshots'): starts the account, then takes the script's steps
// and prints the `MESSENGER` lines the gate judges. The app builds it only when the launch options are honoured (development
// builds or `EXPO_PUBLIC_WISESIP_AUTOMATION=1`). A line never carries a text, a password, a key or a state blob; a text
// is shown as its length and the first 12 hex digits of its SHA-256 (`AutomationLine`).
//
// Differences from Swift, by platform: the gate acknowledges a picture with the deep link
// `wisesip-messenger://ack?shot=<name>` (`simctl openurl` / `adb am start`), not a file in `--shots-dir`, so every
// `screenshot` step waits for it; `window` is always 0 (the gate takes the device's screen); the decoded pictures are the
// Core's count (`stats().videoFramesDecoded`), as JS sees no frames.
import { AccountService } from '../kit/accountService';
import type { AppEvent, CallHandleID } from '../kit/appEvent';
import { banners } from '../kit/conversation';
import { DemoSeed } from '../kit/demoSeed';
import type { ChatTarget } from '../kit/chatList';
import type { LaunchAccount, LaunchOptions, ScriptStep } from '../kit/launchOptions';
import type { ScreenRoute } from '../kit/screenRoute';
import type { AppModel } from '../model/appModel';
import { AutomationLine } from './lines';

/** Runs `action` once after `ms` milliseconds; returns its cancel (the shape of `ManualTime.schedule`). */
export type Schedule = (ms: number, action: () => void) => () => void;

export interface Clock {
  /** Milliseconds since 1970. */
  now: () => number;
  schedule: Schedule;
}

const systemClock: Clock = {
  now: Date.now,
  schedule: (ms, action) => {
    const timer = setTimeout(action, ms);
    return () => clearTimeout(timer);
  },
};

/** Where the gate's acknowledgements of a picture come from. */
export interface AckSource {
  /** Calls `listener` with the shot name of each acknowledgement; returns the unsubscribe function. */
  subscribe(listener: (shot: string) => void): () => void;
}

/** The shot `<name>` of `wisesip-messenger://ack?shot=<name>`; null for any other link. */
export function shotOfAck(url: string): string | null {
  const match = /^wisesip-messenger:\/{2,3}ack\?(.*)$/.exec(url);
  if (!match) return null;
  for (const pair of match[1].split('&')) {
    const at = pair.indexOf('=');
    if (at > 0 && pair.slice(0, at) === 'shot') {
      const shot = decodeURIComponent(pair.slice(at + 1));
      return shot === '' ? null : shot;
    }
  }
  return null;
}

/**
 * The acknowledgements as the app hears them: it hands every link it opens to `receive` (`Linking.getInitialURL` and the
 * `url` event), and the runner subscribes.
 */
export class ShotAcks implements AckSource {
  private readonly listeners = new Set<(shot: string) => void>();

  /** True when `url` was an acknowledgement (the app then ignores the link). */
  receive(url: string): boolean {
    const shot = shotOfAck(url);
    if (shot === null) return false;
    for (const listener of [...this.listeners]) listener(shot);
    return true;
  }

  subscribe(listener: (shot: string) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }
}

export interface AutomationRunnerOptions {
  model: AppModel;
  options: LaunchOptions;
  route: ScreenRoute;
  acks: AckSource;
  /** Default: `Date.now` and `setTimeout`. */
  time?: Clock;
  /** One line of the log the gate reads (default `console.log`). */
  emit?: (line: string) => void;
  /** After a `quit` step stopped the accounts (default: nothing; a mobile app is not made to exit itself). */
  exit?: () => void;
  /**
   * Stores the CA the options name (`caFile` or `caPem`) with the profiles' CA files and resolves with its stored name
   * (the app wires `CADirectory`). Absent: the account starts without a CA.
   */
  importCA?: (options: LaunchOptions) => Promise<string | null>;
}

export class AutomationRunner {
  private readonly model: AppModel;
  private readonly options: LaunchOptions;
  private readonly route: ScreenRoute;
  private readonly acks: AckSource;
  private readonly time: Clock;
  private readonly out: (line: string) => void;
  private readonly exit: () => void;
  private readonly importCA: ((options: LaunchOptions) => Promise<string | null>) | undefined;
  private readonly video = new Map<CallHandleID, boolean>();
  private readonly pollers = new Map<CallHandleID, () => void>();
  private readonly decoded = new Map<CallHandleID, number>();
  /** The incoming call screen has appeared and no answer has used it yet. */
  private incomingScreenShown = false;

  constructor({ model, options, route, acks, time, emit, exit, importCA }: AutomationRunnerOptions) {
    this.model = model;
    this.options = options;
    this.route = route;
    this.acks = acks;
    this.time = time ?? systemClock;
    this.out = emit ?? ((line) => console.log(line));
    this.exit = exit ?? (() => undefined);
    this.importCA = importCA;
    model.eventObserver = (event) => this.observe(event);
    model.screenObserver = (name) => {
      this.emit(AutomationLine.screen(name));
      if (name === 'incoming-call') this.incomingScreenShown = true;
    };
  }

  // Output

  private emit(line: string): void {
    this.out(line);
  }

  /** An error is named by its type (never its text, which may carry a value). */
  private fail(what: string, error: unknown): void {
    const name = error instanceof Error ? error.name : typeof error;
    this.emit(`MESSENGER error ${what} ${name}`);
  }

  // Events (after the services handled them)

  private observe(event: AppEvent): void {
    switch (event.type) {
      case 'registration':
        if (event.state.kind === 'registered') this.emit(AutomationLine.registered(event.user));
        return;
      case 'received':
        this.emit(AutomationLine.received(event.from, event.encrypted, event.text));
        return;
      case 'delivered':
        this.emit(AutomationLine.delivered(event.id));
        return;
      case 'keyChanged': {
        this.emit(AutomationLine.keyChanged(event.peer));
        // The banners the conversation shows for the peer (the view draws the same list): one while the change awaits a decision.
        const trust = this.model.chat.trust(event.user, event.peer);
        if (trust.kind === 'keyChanged') this.emit(AutomationLine.banner(event.peer, banners(trust).length));
        return;
      }
      case 'incoming': {
        const withVideo = this.model.calls.call(event.call)?.hasVideo ?? false;
        this.video.set(event.call, withVideo);
        this.emit(AutomationLine.call('incoming', withVideo));
        return;
      }
      case 'callChanged': {
        const id = event.call;
        const hasVideo = this.model.calls.call(id)?.hasVideo;
        if (hasVideo !== undefined) this.video.set(id, hasVideo);
        const withVideo = this.video.get(id) ?? false;
        switch (event.phase.kind) {
          case 'ringing':
          case 'connecting':
            this.emit(AutomationLine.call(event.phase.kind, withVideo));
            return;
          case 'active':
            this.emit(AutomationLine.call('active', withVideo));
            this.pollPictures(id);
            return;
          case 'ended':
            this.emit(AutomationLine.call('ended', withVideo));
            this.pollers.get(id)?.();
            this.pollers.delete(id);
            this.decoded.delete(id);
            this.video.delete(id);
            return;
        }
        return;
      }
      case 'trusted':
      case 'undecryptable':
        return;
    }
  }

  /** While the call is active: prints the pictures the Core has decoded, and its video counters, once a second. */
  private pollPictures(id: CallHandleID): void {
    if (this.pollers.has(id) || this.model.calls.call(id) === null) return;
    let cancel: () => void = () => undefined;
    let stopped = false;
    const tick = (): void => {
      const call = this.model.calls.call(id);
      if (stopped || call === null) return;
      void this.model.backend.phone.stats(call.id).then(
        (stats) => {
          if (stopped) return;
          const count = stats?.videoFramesDecoded ?? this.decoded.get(id) ?? 0;
          this.decoded.set(id, count);
          this.emit(AutomationLine.videoDecoded(count));
          if (stats) {
            this.emit(`MESSENGER audio stats rtp-sent=${stats.audioRtpSent} rtp-received=${stats.audioRtpReceived}`);
            this.emit(`MESSENGER video stats rtp-sent=${stats.videoRtpSent} rtp-received=${stats.videoRtpReceived} `
              + `encoded=${stats.videoFramesEncoded} core-decoded=${stats.videoFramesDecoded}`);
          }
        },
        () => undefined,
      ).finally(() => {
        if (!stopped) cancel = this.time.schedule(1_000, tick);
      });
    };
    cancel = this.time.schedule(1_000, tick);
    this.pollers.set(id, () => {
      stopped = true;
      cancel();
    });
  }

  // Run

  /**
   * Starts what the app would start at launch, adds the account the options name, waits until it is registered, then
   * takes the script's steps. Resolves when the script is done (with a `quit` step, after the accounts stopped).
   */
  async run(): Promise<void> {
    this.emit(AutomationLine.started(this.options.account?.user));
    // The ended call waits for its picture (`shoot` closes it): a slow capture must not meet the next screen.
    if (this.options.shotsDir !== undefined) this.model.callCenter.endedHold = 60;
    await this.model.accounts.restoreAtLaunch();
    let user: string | null;
    const account = this.options.account;
    if (account) {
      user = account.user;
      try {
        await this.addAccount(account);
      } catch (error) {
        this.fail('account', error);
      }
    } else {
      user = this.model.store.profiles()[0]?.user ?? null;
    }
    if (user === null) return this.finish();
    if (this.options.seed) {
      try {
        DemoSeed.apply(this.model.store, user, this.time.now());
      } catch (error) {
        this.fail('seed', error);
      }
    }
    const me = user;
    if (!(await this.until(30, () => this.model.accounts.status(me).kind === 'registered'))) {
      this.emit('MESSENGER error register-timeout');
      return this.finish();
    }
    this.emitChatsCount();
    for (const step of this.options.script) {
      if (step.kind === 'quit') break;
      await this.take(step, me);
    }
    await this.finish();
  }

  /** The chats of every account in the store (the restart gate compares the count across a relaunch). */
  private emitChatsCount(): void {
    this.emit(AutomationLine.chatsCount(this.model.store.chats('').length));
  }

  /**
   * A script with a `quit` step prints the chats the store holds, stops the accounts (they unregister) and exits; without
   * one the app stays up.
   */
  private async finish(): Promise<void> {
    if (!this.options.script.some((step) => step.kind === 'quit')) return;
    this.emitChatsCount();
    await this.model.stop();
    this.exit();
  }

  private async addAccount(account: LaunchAccount): Promise<void> {
    const stored = this.model.store.profiles().find((p) => p.user === account.user);
    const profile = { ...(stored ?? AccountService.newProfile(account.user, account.host)) };
    profile.domain = account.host;
    profile.port = account.port;
    profile.transportRaw = this.options.transport ?? 'tls';
    // A stored account keeps the CA it imported (as the Swift runner keeps its copy): a second copy would be a new file
    // name, so a relaunch would restart the account it just started and leave a copy per launch.
    const launchCA = this.options.caFile !== undefined || this.options.caPem !== undefined;
    if (this.importCA && launchCA && !stored?.caFileName) {
      const name = await this.importCA(this.options);
      if (name !== null) profile.caFileName = name;
    }
    await this.model.accounts.save(profile, account.password, { editing: stored !== undefined });
  }

  private async take(step: ScriptStep, user: string): Promise<void> {
    switch (step.kind) {
      case 'wait':
        await this.sleep(step.seconds * 1_000);
        return;
      case 'text': {
        await this.model.chat.send(step.text, step.peer, user);
        const chat = this.model.store.chat(user, step.peer);
        const sent = chat
          ? [...this.model.store.messages(chat.id)].reverse().find((m) => m.outgoing && !m.isSystem && m.text === step.text)
          : undefined;
        if (sent && sent.stateRaw !== 'failed' && sent.coreID !== null) this.emit(AutomationLine.sent(sent.coreID, step.text));
        else this.emit(AutomationLine.sendFailed(sent?.failureReason ?? 'unknown'));
        return;
      }
      case 'call':
        try {
          await this.model.callCenter.call(step.peer, user, step.video);
        } catch (error) {
          this.fail('call', error);
        }
        return;
      case 'answer': {
        // Answers once the incoming call screen is up, as a person would (the gate wants its line before "call active").
        const up = await this.until(30, () => this.model.callCenter.ringing !== null && this.incomingScreenShown);
        const id = this.model.callCenter.ringing;
        if (!up || id === null) return this.emit('MESSENGER error no-incoming-call');
        this.incomingScreenShown = false;
        try {
          await this.model.callCenter.answer(id, true);
        } catch (error) {
          this.fail('answer', error);
        }
        return;
      }
      case 'hangUp':
        try {
          await this.model.callCenter.hangUpShown();
        } catch (error) {
          this.fail('hang-up', error);
        }
        return;
      case 'acceptKey':
        try {
          await this.model.chat.acceptKeyChange(user, step.peer);
        } catch (error) {
          this.fail('accept-key', error);
        }
        return;
      case 'open':
      case 'screen':
        if (step.kind === 'screen' && step.screen === 'contact') {
          // The safety number is there once an encrypted message has come or gone.
          if (!(await this.until(30, () => this.hasSafetyNumber(this.route.chat))))
            return this.emit('MESSENGER error safety-number-timeout');
        }
        if (!this.route.apply(step, user)) this.emit('MESSENGER error screen-not-available');
        return;
      case 'screenshot':
        await this.shoot(step.name);
        return;
      case 'quit':
        return;
    }
  }

  private hasSafetyNumber(target: ChatTarget | null): boolean {
    if (!target) return false;
    return this.model.chat.trust(target.user, target.peer).kind !== 'unknown';
  }

  /**
   * A screenshot step: waits for the screen the name stands for (the call screens come with a real call), then announces
   * `MESSENGER shot <name> window=0` and holds the screen until the gate acknowledges it with
   * `wisesip-messenger://ack?shot=<name>`. No acknowledgement in 30 s fails the run loudly.
   */
  private async shoot(name: string): Promise<void> {
    const center = this.model.callCenter;
    switch (name) {
      case 'incoming-call':
        if (!(await this.until(30, () => center.ringing !== null && this.incomingScreenShown)))
          return this.emit(`MESSENGER error shot-${name}`);
        break;
      case 'active-call':
        // The test pattern must be on the screen: pictures have been decoded for a while.
        if (!(await this.until(40, () => center.active !== null && (this.decoded.get(center.active) ?? 0) >= 30)))
          return this.emit(`MESSENGER error shot-${name}`);
        break;
      case 'ended-call':
        if (!(await this.until(10, () => center.ended !== null))) return this.emit(`MESSENGER error shot-${name}`);
        break;
      default:
        break;
    }
    // Let the screen settle after the step that brought it up.
    await this.sleep(1_000);
    let acked = false;
    const unsubscribe = this.acks.subscribe((shot) => {
      if (shot === name) acked = true;
    });
    try {
      this.emit(`MESSENGER shot ${name} window=0`);
      if (!(await this.until(30, () => acked))) this.emit(`MESSENGER error shot-ack-timeout ${name}`);
    } finally {
      unsubscribe();
      if (name === 'ended-call') center.dismissEnded();
    }
  }

  private sleep(ms: number): Promise<void> {
    return new Promise((resolve) => {
      this.time.schedule(ms, resolve);
    });
  }

  /** Polls `condition` every 200 ms until it holds; false after `timeout` seconds. */
  private async until(timeout: number, condition: () => boolean): Promise<boolean> {
    const end = this.time.now() + timeout * 1_000;
    while (this.time.now() < end) {
      if (condition()) return true;
      await this.sleep(200);
    }
    return condition();
  }
}
