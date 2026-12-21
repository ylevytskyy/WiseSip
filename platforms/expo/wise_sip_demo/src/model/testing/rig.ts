import { parseLaunchArgs } from '../../kit/launch';
import { ManualClock, SimulatedPhone, type SimulatedOptions } from '../../phone/simulated';
import { PhoneModel, type PhoneModelOptions } from '../phoneModel';
import { toViewState } from '../viewState';

/** 2026-01-01 07:05:13 local time: the log shows clock times as local hours, minutes and seconds, as Swift does. */
export const START = new Date(2026, 0, 1, 7, 5, 13).getTime();

export interface RigOptions {
  /** Users of the accounts launched (the first as --user, the rest as --account); all at 127.0.0.1:5070 with the password "pw". */
  users?: string[];
  sim?: SimulatedOptions;
  model?: Partial<PhoneModelOptions>;
  extraArgs?: string[];
  /** Do not let the launch finish (the phones are not made yet) before returning. */
  noSettle?: boolean;
  /** Launch with --synthetic (the default): the test pattern and tone, so no camera or microphone is asked for. */
  synthetic?: boolean;
}

/** Lets every promise that is waiting run (the simulated phone and the stores answer in microtasks only). */
export async function flush(): Promise<void> {
  for (let i = 0; i < 60; i++) await Promise.resolve();
}

/** A PhoneModel over a simulated phone and a manual clock, launched with accounts as the command line would. */
export async function makeRig(options: RigOptions = {}) {
  const users = options.users ?? ['1001', '1003'];
  const clock = new ManualClock(START);
  const sim = new SimulatedPhone({ clock, registerDelayMs: 300, ringDelayMs: 500, answerDelayMs: 1500, ...options.sim });
  const args = ['--user', users[0], '--password', 'pw', '--server', '127.0.0.1', '--port', '5070', '--auto-register'];
  if (options.synthetic !== false) args.push('--synthetic');
  for (const user of users.slice(1)) args.push('--account', user + ':pw');
  args.push(...(options.extraArgs ?? []));
  const model = await PhoneModel.create({ phone: sim, clock, launch: parseLaunchArgs(args), ...options.model });
  if (!options.noSettle) await flush();
  /** Moves the clock and lets what that started finish. */
  const advance = async (ms: number) => {
    clock.advance(ms);
    await flush();
  };
  const view = () => toViewState(model);
  return { clock, sim, model, advance, view };
}
export type Rig = Awaited<ReturnType<typeof makeRig>>;
