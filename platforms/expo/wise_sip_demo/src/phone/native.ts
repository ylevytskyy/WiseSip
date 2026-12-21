import { Linking, Platform, Settings } from 'react-native';
import { AccountStore, type KeyValueStorage } from '../kit/accountStore';
import { parseLaunchQuery, toToneHz, type LaunchOptions } from '../kit/launch';
import { createConferenceTrace, type ConferenceTrace } from '../kit/conferenceTrace';
import { createSecretStore } from '../kit/secrets';
import { createSettingsStorage } from '../kit/settings';
import { runScript, type Sleep } from '../model/launch';
import { PhoneModel } from '../model/phoneModel';
import { startWebApp } from '../model/web';
import { createElement } from 'react';
import type { Clock } from './simulated';
import type { WiseSipPhone } from './types';

/** Where the sample drives the native module `wisesip-expo` (Platform.OS values); everywhere else the simulated phone stays. */
const NATIVE_PLATFORMS: readonly string[] = ['ios', 'android'];

/** What the app needs to draw: the model, and the end of the launch script. */
export interface LiveApp {
  model: PhoneModel;
  /** Resolves when the launch script has run to its end (at once without one). */
  scriptDone: Promise<void>;
}

/** The native video views of `wisesip-expo` (src/view/stage/videoViews.tsx provides them to the stage). */
export interface NativeVideoViews {
  Remote: React.ComponentType<{ callId: string; style?: object; onFrameCount?: (count: number) => void }>;
  Preview: React.ComponentType<{ style?: object }>;
}

/**
 * Whether this build honours launch steps (a deep link or launch arguments: accounts with passwords, a PBX address, auto-answer, a script).
 * Only a development build (`__DEV__`) and a build made with the build-time flag EXPO_PUBLIC_WISESIP_AUTOMATION=1 (set by
 * scripts/run-expo-sample.sh and scripts/verify-expo-sample.sh alone) do; in any other build every link and argument is ignored.
 * The flag is read as `process.env.EXPO_PUBLIC_WISESIP_AUTOMATION` so that Metro inlines it at build time.
 */
export function automationAllowed(
  build: { dev: boolean; flag: string | undefined } = { dev: __DEV__, flag: process.env.EXPO_PUBLIC_WISESIP_AUTOMATION },
): boolean {
  return build.dev || build.flag === '1';
}

const isOn = (v: string | undefined) => v === '1' || v === 'true';

/**
 * `wisesip://launch?accounts=1001:pw&server=127.0.0.1&port=5070&transport=udp&synthetic=1&silent=1&auto-register=1&script=call=1003`
 * (accounts and script as parseLaunchQuery reads them), or the same names as launch arguments of the app
 * (`xcrun simctl launch <device> <bundle> -accounts 1001:pw -script call=1003`), read through `argument`.
 * A name in the link wins over the argument of that name; anything unknown or malformed is ignored.
 */
export function parseNativeLaunch(url: string | null, argument: (name: string) => string | undefined = () => undefined): LaunchOptions {
  const query = new Map<string, string>();
  const at = url === null ? -1 : url.indexOf('?');
  for (const pair of at < 0 ? [] : url!.slice(at + 1).split('#')[0].split('&')) {
    const eq = pair.indexOf('=');
    if (eq <= 0) continue;
    let value = pair.slice(eq + 1);
    try { value = decodeURIComponent(value); } catch { /* keep the raw text */ }
    if (!query.has(pair.slice(0, eq))) query.set(pair.slice(0, eq), value);
  }
  const get = (name: string): string | undefined => query.get(name) ?? argument(name);
  const accounts = get('accounts');
  const script = get('script');
  const o = parseLaunchQuery(
    '?accounts=' + encodeURIComponent(accounts ?? '').replace(/%3A/gi, ':').replace(/%2C/gi, ',') + '&script=' + encodeURIComponent(script ?? ''),
  );
  const server = get('server');
  if (server) o.server = server;
  const port = get('port');
  if (port !== undefined && /^\d+$/.test(port) && Number(port) <= 65535) o.port = Number(port);
  const transport = get('transport')?.toLowerCase();
  if (transport === 'udp') o.tcp = false;
  else if (transport === 'tcp') o.tcp = true;
  o.synthetic = isOn(get('synthetic'));
  o.microphoneToneHz = toToneHz(get('tone-hz'));
  o.silent = isOn(get('silent'));
  o.autoRegister = isOn(get('auto-register'));
  o.autoAnswer = isOn(get('auto-answer'));
  return o;
}

/** The launch arguments of the app, as iOS keeps them (NSUserDefaults' argument domain): `-name value`. Android launches by deep link (`adb shell am start -d wisesip://launch?...`). */
export function launchArgument(name: string): string | undefined {
  try {
    const value = Platform.OS === 'ios' ? (Settings.get(name) as unknown) : undefined;
    return typeof value === 'string' ? value : undefined;
  } catch {
    return undefined; // no settings module (a test, a platform without NSUserDefaults)
  }
}

/** The native phone: the module `wisesip-expo` (loaded only on a platform that has it). */
export function loadNativePhone(): WiseSipPhone {
  // eslint-disable-next-line @typescript-eslint/no-require-imports -- the native module exists on iOS and Android only
  return (require('wisesip-expo') as { default: WiseSipPhone }).default;
}

/**
 * The native views. In an automation build the remote view says `EXPO_VIDEO frames=<n>` (n: the pictures that view has drawn since it began
 * showing the call, about once a second), the line scripts/verify-expo-sample.sh wants to see.
 */
export function loadVideoViews(automation: boolean = automationAllowed()): NativeVideoViews {
  // eslint-disable-next-line @typescript-eslint/no-require-imports -- the native module exists on iOS and Android only
  const m = require('wisesip-expo') as {
    WiseSipVideoView: NativeVideoViews['Remote'];
    WiseSipPreviewView: NativeVideoViews['Preview'];
  };
  if (!automation) return { Remote: m.WiseSipVideoView, Preview: m.WiseSipPreviewView };
  const Native = m.WiseSipVideoView;
  const Remote: NativeVideoViews['Remote'] = (props) =>
    createElement(Native, { ...props, onFrameCount: (count: number) => console.log(`EXPO_VIDEO frames=${count}`) });
  return { Remote, Preview: m.WiseSipPreviewView };
}

/** True when the sample drives the native module on this platform. */
export const usesNativePhone = (os: string = Platform.OS): boolean => NATIVE_PLATFORMS.includes(os);

/** The saved accounts of the device: profiles in AsyncStorage, passwords in the keychain (expo-secure-store). */
export async function openNativeStore(storage: KeyValueStorage = createSettingsStorage()): Promise<AccountStore> {
  return AccountStore.open({ storage, secrets: createSecretStore() });
}

export interface StartDeps {
  /** Whether launch steps are honoured; defaults to `automationAllowed()` (this build). */
  automation?: boolean;
  loadPhone?: () => WiseSipPhone;
  /** The deep link the app was opened with. */
  initialUrl?: () => Promise<string | null>;
  argument?: (name: string) => string | undefined;
  openStore?: () => Promise<AccountStore>;
  clock?: Clock;
  sleep?: Sleep;
}

/**
 * Says `EXPO_CALL decoded=<pictures> audio_frames=<packets>` once per call, when the call's counters show media received
 * (30 pictures decoded, 100 audio packets received): the line an automated run looks for. What the far end received is asserted from its
 * own log (scripts/verify-expo-sample.sh), not here.
 */
function logCallCounters(model: PhoneModel): void {
  let reported = false;
  model.subscribe(() => {
    const counters = model.stats;
    if (!model.isCallActive) reported = false;
    else if (!reported && counters && counters.videoFramesDecoded >= 30 && counters.audioRtpReceived >= 100) {
      reported = true;
      console.log(`EXPO_CALL decoded=${counters.videoFramesDecoded} audio_frames=${counters.audioRtpReceived}`);
    }
  });
}

/** Prints the phone's events as the `CONFERENCE <unix_ms> <what>` lines scripts/lib/multi-account-judge.sh reads (automation builds only). */
function traceConference(phone: WiseSipPhone, clock?: Clock): ConferenceTrace {
  const trace = createConferenceTrace({
    userOf: (account) => account.split('@')[0],
    now: () => (clock ? clock.now() : Date.now()),
    schedule: (fn, ms) => { if (clock) clock.setTimeout(fn, ms); else setTimeout(fn, ms); },
    emit: (line) => console.log(line),
  });
  phone.subscribe((event) => trace.onEvent(event));
  return trace;
}

const realSleep: Sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * The app's model for this platform: PhoneModel over the native module on iOS and Android (launched by the deep link or the launch
 * arguments, else by the accounts saved in the store), PhoneModel over the simulated phone elsewhere (launched by the address).
 */
export async function startApp(os: string, search: string, deps: StartDeps = {}): Promise<LiveApp> {
  if (!usesNativePhone(os)) return startWebApp(search);
  const phone = (deps.loadPhone ?? loadNativePhone)();
  // A release build without the automation flag never reads the link or the arguments, and never prints them.
  const automation = deps.automation ?? automationAllowed();
  const url = automation ? await (deps.initialUrl ?? (() => Linking.getInitialURL()))() : null;
  const launch = parseNativeLaunch(url ?? null, automation ? (deps.argument ?? launchArgument) : () => undefined);
  // Launch accounts make an ephemeral session with a store of its own; otherwise the saved accounts are the app's.
  const store = launch.isEphemeral ? undefined : await (deps.openStore ?? openNativeStore)();
  // The trace listens before any account is added: the phone keeps no event for a late listener.
  const trace = automation ? traceConference(phone, deps.clock) : undefined;
  const model = await PhoneModel.create({ phone, launch, store, clock: deps.clock });
  logCallCounters(model);
  const sleep = deps.sleep ?? realSleep;
  const scriptDone = (async () => {
    await sleep(0);
    await runScript(model, launch.script, sleep, trace && ((step) => {
      if (step.kind === 'hangUp' || step.kind === 'hangUpAccount') trace.hangingUp();
    }));
    if (automation) console.log('EXPO_SCRIPT done');
  })();
  return { model, scriptDone };
}
