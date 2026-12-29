// The automation runner (port of platforms/swift/Examples/Messenger/Sources/WiseSipMessenger/Automation/AutomationRunner.swift,
// which has no Swift tests) over the simulated phone and a manual clock.
import { AccountService } from '../../kit/accountService';
import { LaunchAccount, type LaunchOptions, type ScriptStep, defaultLaunchOptions } from '../../kit/launchOptions';
import { MemoryChatStore } from '../../kit/memoryStore';
import { ScreenRoute } from '../../kit/screenRoute';
import { MemorySecrets } from '../../kit/secrets';
import { AppModel } from '../../model/appModel';
import { ManualTime, SimulatedPhone, type SimulatedOptions } from '../../phone/simulated';
import { AutomationRunner, ShotAcks, shotOfAck } from '../runner';

interface Rig {
  time: ManualTime;
  phone: SimulatedPhone;
  model: AppModel;
  route: ScreenRoute;
  acks: ShotAcks;
  lines: string[];
  exits: number;
  runner: AutomationRunner;
}

function options(script: ScriptStep[], more: Partial<LaunchOptions> = {}): LaunchOptions {
  return { ...defaultLaunchOptions(), account: new LaunchAccount('1221', 'test1221', 'sim.test', 5071), script, ...more };
}

async function rig(launch: LaunchOptions, phoneOptions: SimulatedOptions = {}): Promise<Rig> {
  const time = new ManualTime(1_800_000_000_000);
  const phone = new SimulatedPhone({ now: time.now, schedule: time.schedule, farEndAnswers: true, ...phoneOptions });
  const model = await AppModel.create({
    dataDirectory: '/data/messenger', phone, media: 'synthetic', store: new MemoryChatStore(), secrets: new MemorySecrets(),
    namespace: 'ns', now: time.now, after: (seconds, action) => void time.schedule(seconds * 1000, action),
  });
  const route = new ScreenRoute();
  const acks = new ShotAcks();
  const r = { time, phone, model, route, acks, lines: [] as string[], exits: 0 } as Rig;
  r.runner = new AutomationRunner({
    model, options: launch, route, acks, time: { now: time.now, schedule: time.schedule },
    emit: (line) => r.lines.push(line), exit: () => (r.exits += 1),
  });
  return r;
}

/** Lets `ms` of simulated time pass in 100 ms steps, running the promises between them. */
async function pass(time: ManualTime, ms = 0): Promise<void> {
  const settle = async () => {
    for (let i = 0; i < 30; i += 1) {
      await Promise.resolve();
      time.advance(0);
    }
  };
  await settle();
  for (let done = 0; done < ms; done += 100) {
    time.advance(Math.min(100, ms - done));
    await settle();
  }
}

/** Runs the script to its end, letting up to `ms` of simulated time pass. */
async function runFor(r: Rig, ms: number): Promise<boolean> {
  let finished = false;
  void r.runner.run().then(() => (finished = true));
  await pass(r.time, ms);
  return finished;
}

describe('AutomationRunner', () => {
  it('prints a text, a call and its hang-up in order, a text only as its length and hash', async () => {
    const text = 'Привіт, 1212';
    const r = await rig(options([
      { kind: 'text', peer: '1212', text }, { kind: 'wait', seconds: 1 }, { kind: 'call', peer: '1212', video: true },
      { kind: 'wait', seconds: 3 },
      { kind: 'hangUp' },
    ]));
    expect(await runFor(r, 10_000)).toBe(true);
    const sent = r.lines.find((l) => l.startsWith('MESSENGER sent '))!;
    const id = sent.split(' ')[2];
    expect(r.lines.filter((l) => !/^MESSENGER (video|audio stats)/.test(l))).toEqual([
      'MESSENGER started 1221',
      'MESSENGER registered 1221',
      'MESSENGER chats count=0',
      `MESSENGER sent ${id} len=18 sha=85f792e903cb`,
      `MESSENGER delivered ${id}`,
      'MESSENGER call connecting video=1',
      'MESSENGER call ringing video=1',
      'MESSENGER call active video=1',
      'MESSENGER call ended video=1',
    ]);
    expect(r.lines.join('\n')).not.toContain('Привіт');
    expect(r.lines.join('\n')).not.toContain('test1221');
    await r.model.stop();
  });

  it('counts the decoded pictures of an active video call once a second', async () => {
    const r = await rig(options([{ kind: 'call', peer: '1212', video: true }, { kind: 'wait', seconds: 6 }, { kind: 'hangUp' }]));
    await runFor(r, 10_000);
    const decoded = r.lines.filter((l) => l.startsWith('MESSENGER video decoded='));
    expect(decoded.length).toBeGreaterThanOrEqual(2);
    expect(Number(decoded[1].split('=')[1])).toBeGreaterThan(Number(decoded[0].split('=')[1]));
    expect(r.lines.some((l) => /^MESSENGER audio stats rtp-sent=\d+ rtp-received=\d+$/.test(l))).toBe(true);
    expect(r.lines.some((l) => /^MESSENGER video stats rtp-sent=\d+ rtp-received=\d+ encoded=\d+ core-decoded=\d+$/.test(l))).toBe(true);
    const ended = r.lines.indexOf('MESSENGER call ended video=1');
    expect(r.lines.slice(ended).some((l) => l.startsWith('MESSENGER video'))).toBe(false);
    await r.model.stop();
  });

  it('prints a received text as its length and hash and a key change with its banner', async () => {
    const r = await rig(options([{ kind: 'wait', seconds: 60 }]));
    void r.runner.run();
    await pass(r.time, 2_000);
    r.phone.receiveText('1212', '1221', 'abc');
    await pass(r.time, 1_000);
    r.phone.rekey('1212');
    r.phone.receiveText('1212', '1221', 'secret');
    await pass(r.time, 1_000);
    expect(r.lines).toContain('MESSENGER received from=1212 encrypted=1 len=3 sha=ba7816bf8f01');
    const changed = r.lines.indexOf('MESSENGER key-changed 1212');
    expect(changed).toBeGreaterThan(0);
    expect(r.lines[changed + 1]).toBe('MESSENGER banner 1212 count=1');
    expect(r.lines.join('\n')).not.toContain('secret');
    await r.model.stop();
  });

  it('prints the chats the store holds once registered and again before a quit', async () => {
    const r = await rig(options([{ kind: 'text', peer: '1212', text: 'abc' }, { kind: 'wait', seconds: 1 }, { kind: 'quit' }]));
    expect(await runFor(r, 5_000)).toBe(true);
    const counts = r.lines.filter((l) => l.startsWith('MESSENGER chats '));
    expect(counts).toEqual(['MESSENGER chats count=0', 'MESSENGER chats count=1']);
    expect(r.lines.indexOf('MESSENGER chats count=0')).toBe(r.lines.indexOf('MESSENGER registered 1221') + 1);
    expect(r.lines[r.lines.length - 1]).toBe('MESSENGER chats count=1');
  });

  it('prints why a text was refused', async () => {
    const r = await rig(options([{ kind: 'text', peer: '1212', text: 'x'.repeat(600) }]));
    await runFor(r, 3_000);
    expect(r.lines).toContain('MESSENGER send-failed tooLong');
    await r.model.stop();
  });

  it('holds a screenshot until the gate acknowledges it, then takes the next step', async () => {
    const r = await rig(options([{ kind: 'screenshot', name: 'chat-list' }, { kind: 'screen', screen: 'calls' }]));
    let finished = false;
    void r.runner.run().then(() => (finished = true));
    await pass(r.time, 20_000);
    expect(r.lines).toContain('MESSENGER shot chat-list window=0');
    expect(finished).toBe(false);
    expect(r.route.section).toBe('chats');
    expect(r.acks.receive('wisesip-messenger://ack?shot=other')).toBe(true);
    await pass(r.time, 1_000);
    expect(finished).toBe(false);
    r.acks.receive('wisesip-messenger://ack?shot=chat-list');
    await pass(r.time, 1_000);
    expect(finished).toBe(true);
    expect(r.route.section).toBe('calls');
    expect(r.lines.some((l) => l.startsWith('MESSENGER error'))).toBe(false);
    await r.model.stop();
  });

  it('fails a screenshot loudly when no acknowledgement comes in 30 s', async () => {
    const r = await rig(options([{ kind: 'screenshot', name: 'chat-list' }]));
    void r.runner.run();
    await pass(r.time, 30_000);
    expect(r.lines).not.toContain('MESSENGER error shot-ack-timeout chat-list');
    await pass(r.time, 2_500);
    expect(r.lines).toContain('MESSENGER error shot-ack-timeout chat-list');
    await r.model.stop();
  });

  it('answers a ringing call once the incoming call screen is up', async () => {
    const r = await rig(options([{ kind: 'answer' }]));
    void r.runner.run();
    await pass(r.time, 2_000);
    r.phone.ring('1212', '1221', true);
    await pass(r.time, 2_000);
    expect(r.lines).toContain('MESSENGER call incoming video=1');
    expect(r.lines).not.toContain('MESSENGER call active video=1');
    r.model.screenObserver?.('incoming-call');
    await pass(r.time, 1_000);
    expect(r.lines.slice(-3)).toEqual(expect.arrayContaining(['MESSENGER screen incoming-call', 'MESSENGER call active video=1']));
    expect(r.lines.indexOf('MESSENGER screen incoming-call')).toBeLessThan(r.lines.indexOf('MESSENGER call active video=1'));
    await r.model.stop();
  });

  it('reports a missing incoming call after 30 s', async () => {
    const r = await rig(options([{ kind: 'answer' }]));
    await runFor(r, 35_000);
    expect(r.lines).toContain('MESSENGER error no-incoming-call');
    await r.model.stop();
  });

  it('reports an account that does not register in 30 s and takes no step', async () => {
    const r = await rig(options([{ kind: 'text', peer: '1212', text: 'abc' }]), { registerDelayMs: 60_000 });
    expect(await runFor(r, 35_000)).toBe(true);
    expect(r.lines).toEqual(['MESSENGER started 1221', 'MESSENGER error register-timeout']);
    await r.model.stop();
  });

  it('seeds the store and keeps an ended call for 60 s when shots are taken', async () => {
    const r = await rig(options([], { seed: true, shotsDir: '/shots' }));
    await runFor(r, 2_000);
    expect(r.model.store.name('1221', '1212')).toBe('Alex');
    expect(r.model.callCenter.endedHold).toBe(60);
    await r.model.stop();
  });

  it('uses the stored account when the options name none', async () => {
    const r = await rig({ ...defaultLaunchOptions(), script: [] });
    await r.model.accounts.save(AccountService.newProfile('1222', 'sim.test'), 'test1222');
    await pass(r.time, 2_000);
    r.lines.length = 0;
    await runFor(r, 2_000);
    expect(r.lines).toEqual(['MESSENGER started', 'MESSENGER chats count=0']);
    await r.model.stop();
  });

  it('opens a chat and refuses a screen that needs one', async () => {
    const r = await rig(options([{ kind: 'screen', screen: 'conversation' }, { kind: 'open', peer: '1212' }]));
    await runFor(r, 3_000);
    expect(r.lines).toContain('MESSENGER error screen-not-available');
    expect(r.route.chat).toEqual({ user: '1221', peer: '1212' });
    await r.model.stop();
  });

  it('stops the accounts and exits on quit, skipping the steps after it', async () => {
    const r = await rig(options([{ kind: 'quit' }, { kind: 'text', peer: '1212', text: 'abc' }]));
    expect(await runFor(r, 3_000)).toBe(true);
    expect(r.exits).toBe(1);
    expect(r.lines.some((l) => l.startsWith('MESSENGER sent'))).toBe(false);
    await expect(r.phone.list()).rejects.toThrow('stopped');
  });

  it('stays up after a script without quit', async () => {
    const r = await rig(options([]));
    expect(await runFor(r, 3_000)).toBe(true);
    expect(r.exits).toBe(0);
    await r.model.stop();
  });
});

describe('shotOfAck', () => {
  it('reads the shot of the gate acknowledgement link and nothing else', () => {
    expect(shotOfAck('wisesip-messenger://ack?shot=chat-list')).toBe('chat-list');
    expect(shotOfAck('wisesip-messenger:///ack?shot=active-call')).toBe('active-call');
    expect(shotOfAck('wisesip-messenger://launch?shot=chat-list')).toBeNull();
    expect(shotOfAck('wisesip-messenger://ack?shot=')).toBeNull();
    expect(shotOfAck('other://ack?shot=a')).toBeNull();
  });
});
