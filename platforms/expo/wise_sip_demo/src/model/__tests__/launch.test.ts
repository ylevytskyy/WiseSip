import { parseScript } from '../../kit/launch';
import { runScript, virtualSleep } from '../launch';
import { makeRig, type Rig } from '../testing/rig';

/** Runs a `--script` value on a rig, with the rig's manual clock moving as the script waits. */
async function run(rig: Rig, script: string): Promise<void> {
  await runScript(rig.model, parseScript(script), virtualSleep(rig.clock));
}

const texts = (rig: Rig) => rig.view().log.map((e) => e.text);

describe('the launch script on a manual clock', () => {
  it('lets the registration finish while it waits, then dials from the dialer and waits for the far end to answer', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=3,call=1003,wait-calls=1,wait=4');
    const v = rig.view();
    expect(v.isRegistered).toBe(true);
    expect(v.call.status).toEqual({ kind: 'active', video: true, held: false, remoteHeld: false });
    expect(v.call.rows.map((r) => [r.accountLabel, r.peer, r.direction, r.elapsedSeconds])).toEqual([['1001@127.0.0.1', '1003', 'outgoing', 4]]);
    // 3 s of waiting, 0.5 s to ring and 1.5 s to answer, then 4 s of call.
    expect(rig.clock.now() - 9 * 1000).toBe(new Date(2026, 0, 1, 7, 5, 13).getTime());
  });

  it('dials audio only with call-audio', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=3,call-audio=1003,wait-calls=1');
    expect(rig.view().call.status).toEqual({ kind: 'active', video: false, held: false, remoteHeld: false });
  });

  it('has the far end speak at the level given while the call runs and is not held', async () => {
    const rig = await makeRig({ model: { farEndLevel: 0.25 } });
    expect(rig.view().call.remoteLevel).toBe(0);
    await run(rig, 'wait=3,call-audio=1003,wait-calls=1,wait=1');
    expect(rig.view().call.remoteLevel).toBe(0.25);
    await run(rig, 'hold,wait=1');
    expect(rig.view().call.remoteLevel).toBe(0);
    await run(rig, 'resume,wait=1');
    expect(rig.view().call.remoteLevel).toBe(0.25);
    await run(rig, 'hang-up,wait=1');
    expect(rig.view().call.remoteLevel).toBe(0);
  });

  it('holds once for hold and resumes only a held call for resume', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=3,call=1003,wait-calls=1,hold,hold,wait=2');
    expect(rig.view().call.status).toMatchObject({ kind: 'active', held: true });
    expect(texts(rig).filter((t) => t.includes('on hold'))).toHaveLength(1);
    await run(rig, 'resume,resume,wait=1');
    expect(rig.view().call.status).toMatchObject({ kind: 'active', held: false });
  });

  it('warns and goes on when 30 s pass before enough calls are active', async () => {
    const rig = await makeRig();
    const before = rig.clock.now();
    await run(rig, 'wait=1,wait-calls=2');
    expect(rig.clock.now() - before).toBeGreaterThanOrEqual(31 * 1000);
    expect(rig.clock.now() - before).toBeLessThan(32 * 1000);
    expect(texts(rig).at(-1)).toBe('script: 2 calls not reached in 30 s (0 active)');
    expect(rig.view().log.at(-1)?.kind).toBe('warning');
  });

  it('mutes, switches the camera, sends tones and hangs up', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=3,call=1003,wait-calls=1,mute,camera-off,digits=12#,wait=1');
    expect(rig.sim.isMuted('1001@127.0.0.1')).toBe(true);
    expect(rig.sim.isCameraEnabled('1001@127.0.0.1')).toBe(false);
    expect(rig.sim.sentDigits('1001@127.0.0.1/1')).toBe('12#');
    await run(rig, 'unmute,camera-on,hang-up,wait=1');
    expect(rig.sim.isMuted('1001@127.0.0.1')).toBe(false);
    expect(rig.sim.isCameraEnabled('1001@127.0.0.1')).toBe(true);
    expect(rig.view().call.status).toEqual({ kind: 'idle' });
    expect(rig.view().recents.records.map((r) => [r.peer, r.outcome.kind])).toEqual([['1003', 'answered']]);
  });

  it('answers and declines the ringing call, and lets an account dial and answer by its user', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=1,call-from=1003:1005,wait=1');
    rig.sim.injectIncoming('1001@127.0.0.1', 'sip:1003@172.20.0.2', true);
    await run(rig, 'wait=1');
    expect(rig.view().call.rows.map((r) => [r.accountLabel, r.phase])).toEqual([['1003@127.0.0.1', 'active'], ['1001@127.0.0.1', 'incoming']]);
    await run(rig, 'answer=1001,wait-calls=2,wait=1');
    expect(rig.view().call.rows.map((r) => r.phase)).toEqual(['active', 'active']);
    await run(rig, 'hold=1003,wait=1');
    expect(rig.view().call.rows.find((r) => r.accountLabel.startsWith('1003'))?.mode).toBe('held');
    await run(rig, 'resume=1003,wait=1');
    expect(rig.view().call.rows.find((r) => r.accountLabel.startsWith('1003'))?.mode).toBe('private');
    await run(rig, 'hang-up=1003,wait=1');
    expect(rig.view().call.rows.map((r) => r.accountLabel)).toEqual(['1001@127.0.0.1']);
    await run(rig, 'hang-up=1001,wait=1');
    expect(rig.view().call.rows).toEqual([]);
    rig.sim.injectIncoming('1001@127.0.0.1', 'sip:1003@172.20.0.2', true);
    await run(rig, 'wait=1,decline');
    expect(rig.view().call.rows).toEqual([]);
    expect(texts(rig).at(-1)).toBe('call declined on 1001@127.0.0.1');
    rig.sim.injectIncoming('1001@127.0.0.1', 'sip:1003@172.20.0.2', true);
    await run(rig, 'wait=1,answer-audio,wait=1');
    expect(rig.view().call.status).toEqual({ kind: 'active', video: false, held: false, remoteHeld: false });
  });

  it('merges and splits calls of two accounts', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=1,call-from=1001:1003,wait=1,call-from=1003:1001,wait-calls=2,merge,wait=1');
    expect(rig.view().call.rows.map((r) => r.mode)).toEqual(['merged', 'merged']);
    await run(rig, 'split=1001,wait=1');
    expect(rig.view().call.rows.map((r) => r.mode)).toEqual(['private', 'held']);
  });

  it('warns about an account that is not there, and ignores screenshot', async () => {
    const rig = await makeRig();
    await run(rig, 'wait=1,hold=9999,screenshot');
    expect(texts(rig).at(-1)).toBe('script: no account 9999');
    expect(rig.view().log.at(-1)?.kind).toBe('warning');
    expect(texts(rig).filter((t) => t.includes('screenshot'))).toEqual([]);
  });

  it('tells the observer each step, before it is taken, in order', async () => {
    const rig = await makeRig();
    const seen: string[] = [];
    await runScript(rig.model, parseScript('wait=1,call=1003,wait-calls=1,hang-up'), virtualSleep(rig.clock), (step) => seen.push(step.kind));
    expect(seen).toEqual(['wait', 'call', 'waitCalls', 'hangUp']);
    expect(rig.view().call.status.kind).not.toBe('active');
  });
});
