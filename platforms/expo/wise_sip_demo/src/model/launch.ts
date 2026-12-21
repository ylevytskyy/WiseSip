import type { ScriptStep } from '../kit/launch';
import type { ManualClock } from '../phone/simulated';
import type { PhoneModel } from './phoneModel';

/** Lets the time of the app pass: for real on the system clock, at once on a manual one. */
export type Sleep = (ms: number) => Promise<void>;

/** Lets every promise that is waiting run (the simulated phone and the stores answer in microtasks only). */
async function settle(): Promise<void> {
  for (let i = 0; i < 60; i++) await Promise.resolve();
}

/** A sleep that moves a manual clock in steps of 100 ms (the poll of `wait-calls`), letting what each step starts finish. */
export function virtualSleep(clock: ManualClock): Sleep {
  return async (ms) => {
    await settle();
    for (let left = ms; left > 0; left -= 100) {
      clock.advance(Math.min(100, left));
      await settle();
    }
  };
}

/** Takes the steps of `--script`, each as its button would (Swift PhoneModel.run); `observer` hears each step just before it is taken. `screenshot` does nothing: a page has no window file. */
export async function runScript(model: PhoneModel, steps: readonly ScriptStep[], sleep: Sleep, observer?: (step: ScriptStep) => void): Promise<void> {
  const activeCalls = () => model.board.rows.filter((r) => r.phase === 'active').length;
  const account = (user: string) => {
    const session = model.sessionOfUser(user);
    if (!session) model.log(`script: no account ${user}`, 'warning');
    return session;
  };
  for (const step of steps) {
    observer?.(step);
    switch (step.kind) {
      case 'wait':
        await sleep(step.seconds * 1000);
        break;
      case 'call':
        model.actions.setTarget(step.target);
        model.call(step.video);
        break;
      case 'waitCalls': {
        const deadline = model.clock.now() + 30_000;
        while (activeCalls() < step.count) {
          if (model.clock.now() >= deadline) {
            model.log(`script: ${step.count} calls not reached in 30 s (${activeCalls()} active)`, 'warning');
            break;
          }
          await sleep(100);
        }
        break;
      }
      case 'answer': {
        const key = model.ringingKey;
        if (key !== undefined) await model.answer(key, step.video);
        break;
      }
      case 'decline': {
        const key = model.ringingKey;
        if (key !== undefined) await model.decline(key);
        break;
      }
      case 'hold':
        if (!model.isHeld) model.toggleHold();
        break;
      case 'resume':
        if (model.isHeld) model.toggleHold();
        break;
      case 'mute':
        model.setMuted(step.on);
        break;
      case 'camera':
        model.setCameraEnabled(step.on);
        break;
      case 'digits':
        for (const digit of step.digits) await model.sendDigit(digit);
        break;
      case 'hangUp':
        await model.hangUp();
        break;
      case 'callFrom': {
        const session = account(step.user);
        if (session) await model.startCall(session, step.target, step.video);
        break;
      }
      case 'answerAccount': {
        const session = account(step.user);
        if (session) await model.answer(session.key, true);
        break;
      }
      case 'holdAccount': {
        const session = account(step.user);
        if (session) await model.hold(session.key);
        break;
      }
      case 'resumeAccount': {
        const session = account(step.user);
        if (session) await model.resume(session.key);
        break;
      }
      case 'hangUpAccount': {
        const session = account(step.user);
        if (session) await model.hangUp(session.key);
        break;
      }
      case 'merge':
        await model.merge();
        break;
      case 'split': {
        const session = account(step.user);
        if (session) await model.split(session.key);
        break;
      }
      case 'screenshot':
        break;
    }
    await settle();
  }
}
