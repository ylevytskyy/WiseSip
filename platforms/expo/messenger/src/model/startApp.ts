// How the app starts: the model over the platform's phone; then, when the launch options ask for automation, the
// automation runner drives the start (Swift `MessengerApp`: the runner's `run`, which restores the saved accounts, adds the
// launch account, seeds and takes the script), else the saved accounts start (`restoreAtLaunch`).
import type { IceServer } from 'wisesip-expo/src/types';

import { type AckSource, type AutomationRunnerOptions, AutomationRunner, type Clock } from '../automation/runner';
import type { AppearanceStore } from '../kit/accountForm';
import type { LaunchAccount, LaunchOptions } from '../kit/launchOptions';
import type { ChatStore } from '../kit/models';
import type { ScreenRoute } from '../kit/screenRoute';
import type { Secrets } from '../kit/secrets';
import type { MessengerPhone } from '../live/liveAccounts';
import { AppModel, type AppModelOptions } from './appModel';

export interface StartOptions {
  launch: LaunchOptions;
  phone: MessengerPhone;
  store: ChatStore;
  secrets: Secrets;
  namespace: string;
  dataDirectory: string;
  caFiles?: AppModelOptions['caFiles'];
  /** Where Settings keeps the appearance (the launch's `appearance` wins for the run, unstored). */
  appearanceStore?: AppearanceStore;
  now?: () => number;
  /** The screen on show (the runner's `open` and `screen` steps set it). */
  route: ScreenRoute;
  /** The gate's acknowledgements of a `screenshot` step (`ShotAcks`, fed by the app's links). */
  acks: AckSource;
  /** Stores the launch's CA (`caFile` or `caPem`) with the profiles' CA files; resolves with its stored name. */
  importCA?: AutomationRunnerOptions['importCA'];
  /** The runner's clock (default the system's). */
  time?: Clock;
  /** The runner's log line (default `console.log`). */
  emit?: (line: string) => void;
}

export interface Started {
  model: AppModel;
  /** The automation runner, when the launch options asked for automation. */
  runner: AutomationRunner | null;
  /** Resolves when the start is over: the runner's script done, or the saved accounts started. */
  done: Promise<void>;
}

/** Launch options that ask the runner to drive the app: a script, the seed, an account or a shots directory. */
export function hasAutomation(launch: LaunchOptions): boolean {
  return launch.script.length > 0 || launch.seed || launch.account !== undefined || launch.shotsDir !== undefined;
}

const turnServer = ({ host, port, user, password }: LaunchAccount): IceServer => ({ kind: 'turnUdp', host, port, user, password });

export async function startApp(options: StartOptions): Promise<Started> {
  const { launch } = options;
  const model = await AppModel.create({
    dataDirectory: options.dataDirectory,
    phone: options.phone,
    media: launch.synthetic ? 'synthetic' : 'automatic',
    store: options.store,
    secrets: options.secrets,
    namespace: options.namespace,
    caFiles: options.caFiles,
    now: options.now,
    appearanceStore: options.appearanceStore,
    appearance: launch.appearance,
  });
  // Before any account starts, and with no automation too: a launch that asks for encryption or ICE must not start an account without.
  model.accounts.mediaEncryption = launch.mediaEncryption;
  model.accounts.keyExchange = launch.keyExchange;
  model.accounts.ice = launch.ice;
  if (launch.followNetwork) model.accounts.followsNetworkChanges = true;
  if (launch.turn) model.accounts.iceServers = [turnServer(launch.turn)];
  if (launch.turnLater) model.accounts.laterIceServers = [turnServer(launch.turnLater)];
  if (!hasAutomation(launch)) {
    await model.accounts.restoreAtLaunch();
    return { model, runner: null, done: Promise.resolve() };
  }
  const runner = new AutomationRunner({
    model, options: launch, route: options.route, acks: options.acks, importCA: options.importCA, time: options.time,
    emit: options.emit,
  });
  // Not awaited: the views show while the runner waits for the registration and takes its steps.
  return { model, runner, done: runner.run() };
}
