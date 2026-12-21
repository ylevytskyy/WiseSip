import { AccountStore, MemoryStorage } from '../../kit/accountStore';
import { makeDraft } from '../../kit/accountProfile';
import { InMemorySecretStore } from '../../kit/secrets';
import { virtualSleep } from '../../model/launch';
import { toViewState } from '../../model/viewState';
import { ManualClock, SimulatedPhone } from '../simulated';
import { automationAllowed, loadVideoViews, parseNativeLaunch, startApp } from '../native';
import type { WiseSipPhone } from '../types';

jest.mock('wisesip-expo', () => ({ WiseSipVideoView: function RemoteView() { return null; }, WiseSipPreviewView: function PreviewView() { return null; } }));

const START = new Date(2026, 0, 1, 7, 5, 13).getTime();
const LINK = 'wisesip://launch?accounts=1001:test1001&server=127.0.0.1&port=5070&transport=udp&synthetic=1&silent=1&auto-register=1&auto-answer=1&script=wait=1,call=1003';

describe('the launch of the native app', () => {
  it('reads accounts, server, media flags and the script from a deep link', () => {
    const o = parseNativeLaunch(LINK);
    expect(o.extraAccounts).toEqual([{ user: '1001', password: 'test1001' }]);
    expect([o.server, o.port, o.tcp]).toEqual(['127.0.0.1', 5070, false]);
    expect([o.synthetic, o.silent, o.autoRegister, o.autoAnswer]).toEqual([true, true, true, true]);
    expect(o.script).toEqual([{ kind: 'wait', seconds: 1 }, { kind: 'call', target: '1003', video: true }]);
    expect(o.isEphemeral).toBe(true);
  });

  it('reads the same keys from the launch arguments of the app', () => {
    const given: Record<string, string> = { accounts: '1001:pw,1003:pw', server: '10.0.0.5', port: '5060', transport: 'tcp', script: 'call-audio=1003' };
    const o = parseNativeLaunch(null, (name) => given[name]);
    expect(o.extraAccounts.map((a) => a.user)).toEqual(['1001', '1003']);
    expect([o.server, o.port, o.tcp]).toEqual(['10.0.0.5', 5060, true]);
    expect(o.script).toEqual([{ kind: 'call', target: '1003', video: false }]);
  });

  it('reads the microphone tone (tone-hz) from the link or an argument, and ignores one that is not a positive whole number of hertz', () => {
    expect(parseNativeLaunch(null, (name) => (name === 'tone-hz' ? '1000' : undefined)).microphoneToneHz).toBe(1000);
    expect(parseNativeLaunch('wisesip://launch?tone-hz=600').microphoneToneHz).toBe(600);
    for (const bad of ['0', '-5', 'abc', '440.5', '']) {
      expect(parseNativeLaunch(null, (name) => (name === 'tone-hz' ? bad : undefined)).microphoneToneHz).toBeUndefined();
    }
    expect(parseNativeLaunch(null, () => undefined).microphoneToneHz).toBeUndefined();
  });

  it('lets the deep link win over an argument of the same name', () => {
    const o = parseNativeLaunch('wisesip://launch?server=1.1.1.1', (name) => (name === 'server' ? '2.2.2.2' : name === 'port' ? '5070' : undefined));
    expect([o.server, o.port]).toEqual(['1.1.1.1', 5070]);
  });

  it('is a plain launch, with no account and no step, when nothing is given', () => {
    const o = parseNativeLaunch(null, () => undefined);
    expect(o.extraAccounts).toEqual([]);
    expect(o.script).toEqual([]);
    expect(o.isEphemeral).toBe(false);
  });

  it('ignores a port that is not a number', () => {
    expect(parseNativeLaunch('wisesip://launch?port=abc').port).toBeUndefined();
  });
});

function fakeNative() {
  const clock = new ManualClock(START);
  return { clock, phone: new SimulatedPhone({ clock, registerDelayMs: 300, ringDelayMs: 500, answerDelayMs: 1500 }) };
}

describe('startApp picks the phone by platform', () => {
  it('drives the native phone on ios and runs the launch script of the deep link over it', async () => {
    const { clock, phone } = fakeNative();
    const loadPhone = jest.fn((): WiseSipPhone => phone);
    const app = await startApp('ios', '', {
      loadPhone, clock, sleep: virtualSleep(clock), initialUrl: async () => 'wisesip://launch?accounts=1001:test1001&server=127.0.0.1&port=5070&synthetic=1&auto-register=1&script=wait=3,call-audio=1003,wait-calls=1,wait=1',
    });
    await app.scriptDone;
    expect(loadPhone).toHaveBeenCalledTimes(1);
    expect(app.model.phone).toBe(phone);
    const v = toViewState(app.model);
    expect(v.accounts.map((a) => [a.label, a.registration.kind])).toEqual([['1001@127.0.0.1', 'registered']]);
    expect(v.call.status).toEqual({ kind: 'active', video: false, held: false, remoteHeld: false });
  });

  it('drives the native phone on android too, launched by the deep link', async () => {
    const { clock, phone } = fakeNative();
    const loadPhone = jest.fn((): WiseSipPhone => phone);
    const app = await startApp('android', '', {
      loadPhone, clock, sleep: virtualSleep(clock), initialUrl: async () => 'wisesip://launch?accounts=1011:test1011&server=10.0.2.2&port=5070&auto-register=1&script=wait=3',
    });
    await app.scriptDone;
    expect(loadPhone).toHaveBeenCalledTimes(1);
    expect(app.model.phone).toBe(phone);
    expect(toViewState(app.model).accounts.map((a) => a.label)).toEqual(['1011@10.0.2.2']);
  });

  it('keeps the simulated phone on the web and never loads the native one', async () => {
    const loadPhone = jest.fn((): WiseSipPhone => { throw new Error('native phone loaded'); });
    const app = await startApp('web', '?accounts=1001:test1001&clock=2026-01-01T07:05:13&script=wait=3', { loadPhone });
    await app.scriptDone;
    expect(loadPhone).not.toHaveBeenCalled();
    expect(app.model.phone).toBeInstanceOf(SimulatedPhone);
  });

  it('logs EXPO_CALL once, with the counters, when a call has decoded 30 pictures and received 100 audio frames', async () => {
    const { clock, phone } = fakeNative();
    const log = jest.spyOn(console, 'log').mockImplementation(() => undefined);
    const app = await startApp('ios', '', {
      loadPhone: () => phone, clock, sleep: virtualSleep(clock),
      initialUrl: async () => 'wisesip://launch?accounts=1001:test1001&server=127.0.0.1&port=5070&synthetic=1&auto-register=1&script=wait=3,call=1003,wait-calls=1,wait=1',
    });
    await app.scriptDone;
    expect(log.mock.calls.filter(([line]) => String(line).startsWith('EXPO_CALL'))).toEqual([]);
    await virtualSleep(clock)(5000);
    const lines = log.mock.calls.map(([line]) => String(line)).filter((line) => line.startsWith('EXPO_CALL'));
    log.mockRestore();
    expect(lines).toHaveLength(1);
    const [, decoded, audio] = /^EXPO_CALL decoded=(\d+) audio_frames=(\d+)$/.exec(lines[0]) ?? [];
    expect(Number(decoded)).toBeGreaterThanOrEqual(30);
    expect(Number(audio)).toBeGreaterThanOrEqual(100);
  });

  it.each(['hang-up', 'hang-up=1001'])('in an automation build, prints the CONFERENCE lines, hanging-up before the hang-up (%s), and EXPO_SCRIPT done at the end of the script', async (hangUp) => {
    const { clock, phone } = fakeNative();
    const log = jest.spyOn(console, 'log').mockImplementation(() => undefined);
    const app = await startApp('ios', '', {
      automation: true, loadPhone: () => phone, clock, sleep: virtualSleep(clock),
      initialUrl: async () => 'wisesip://launch?accounts=1001:test1001&server=127.0.0.1&port=5070&synthetic=1&auto-register=1&script=wait=3,call-audio=1003,wait-calls=1,wait=1,' + hangUp,
    });
    await app.scriptDone;
    const lines = log.mock.calls.map(([line]) => String(line));
    log.mockRestore();
    const at = (re: RegExp) => lines.findIndex((l) => re.test(l));
    expect(at(/^CONFERENCE \d+ registered 1001$/)).toBeGreaterThanOrEqual(0);
    expect(at(/^CONFERENCE \d+ call 1001 active$/)).toBeGreaterThan(at(/^CONFERENCE \d+ registered 1001$/));
    expect(at(/^CONFERENCE \d+ hanging-up$/)).toBeGreaterThan(at(/^CONFERENCE \d+ call 1001 active$/));
    expect(at(/^CONFERENCE \d+ call 1001 ended$/)).toBeGreaterThan(at(/^CONFERENCE \d+ hanging-up$/));
    expect(lines.at(-1)).toBe('EXPO_SCRIPT done');
  });

  it('prints none of it outside an automation build', async () => {
    const { clock, phone } = fakeNative();
    const log = jest.spyOn(console, 'log').mockImplementation(() => undefined);
    // A saved account registers, so the phone raises events a trace would print.
    const store = await AccountStore.open({ storage: new MemoryStorage(), secrets: new InMemorySecretStore() });
    await store.save(makeDraft({ label: 'Office', user: '1011', password: 'secret', domain: '127.0.0.1', portText: '5070', register: true }));
    const app = await startApp('ios', '', { automation: false, loadPhone: () => phone, clock, sleep: virtualSleep(clock), initialUrl: async () => null, openStore: async () => store });
    await app.scriptDone;
    await virtualSleep(clock)(1000);
    expect(toViewState(app.model).accounts.map((a) => a.registration.kind)).toEqual(['registered']);
    const lines = log.mock.calls.map(([line]) => String(line));
    log.mockRestore();
    expect(lines.filter((l) => l.startsWith('CONFERENCE') || l.startsWith('EXPO_SCRIPT'))).toEqual([]);
  });

  it('registers the accounts saved in the store when the launch gives none, and invents none', async () => {
    const { clock, phone } = fakeNative();
    const store = await AccountStore.open({ storage: new MemoryStorage(), secrets: new InMemorySecretStore() });
    await store.save(makeDraft({ label: 'Office', user: '1011', password: 'secret', domain: '127.0.0.1', portText: '5070', register: true }));
    const saved = await startApp('ios', '', { loadPhone: () => phone, clock, sleep: virtualSleep(clock), initialUrl: async () => null, openStore: async () => store });
    await virtualSleep(clock)(1000);
    expect(toViewState(saved.model).accounts.map((a) => [a.label, a.registration.kind])).toEqual([['Office', 'registered']]);

    const bare = fakeNative();
    const empty = await AccountStore.open({ storage: new MemoryStorage(), secrets: new InMemorySecretStore() });
    const none = await startApp('ios', '', { loadPhone: () => bare.phone, clock: bare.clock, sleep: virtualSleep(bare.clock), initialUrl: async () => null, openStore: async () => empty });
    await none.scriptDone;
    expect(toViewState(none.model).accounts).toEqual([]);
  });
});

describe('launch steps are for development and automation builds only', () => {
  const given: Record<string, string> = { accounts: '1001:hunter2', server: '203.0.113.9', script: 'call=900' };
  const emptyStore = () => AccountStore.open({ storage: new MemoryStorage(), secrets: new InMemorySecretStore() });

  it('allows them in a development build', () => {
    expect(automationAllowed({ dev: true, flag: undefined })).toBe(true);
  });

  it('allows them in a release build made with the automation flag set to 1', () => {
    expect(automationAllowed({ dev: false, flag: '1' })).toBe(true);
  });

  it('refuses them in a release build without the flag, or with any other value', () => {
    expect(automationAllowed({ dev: false, flag: undefined })).toBe(false);
    expect(automationAllowed({ dev: false, flag: '' })).toBe(false);
    expect(automationAllowed({ dev: false, flag: '0' })).toBe(false);
    expect(automationAllowed({ dev: false, flag: 'true' })).toBe(false);
  });

  it('ignores a deep link and launch arguments in a release build, starts on the saved accounts, and logs no part of the link', async () => {
    const { clock, phone } = fakeNative();
    const sinks = (['log', 'info', 'warn', 'error', 'debug'] as const).map((m) => jest.spyOn(console, m).mockImplementation(() => undefined));
    const argument = jest.fn((name: string) => given[name]);
    const app = await startApp('android', '', {
      loadPhone: () => phone, clock, sleep: virtualSleep(clock), automation: false, openStore: emptyStore, argument,
      initialUrl: async () => 'wisesip://launch?accounts=1001:hunter2&server=203.0.113.9&auto-answer=1&script=call=900',
    });
    await app.scriptDone;
    await virtualSleep(clock)(2000);
    const printed = sinks.flatMap((s) => s.mock.calls.map((c) => c.join(' ')));
    sinks.forEach((s) => s.mockRestore());
    expect(toViewState(app.model).accounts).toEqual([]);
    expect(app.model.board.rows).toEqual([]);
    expect(argument).not.toHaveBeenCalled();
    expect(printed.join('\n')).not.toMatch(/hunter2|203\.0\.113\.9|wisesip:\/\/launch/);
  });

  it('honours them when the automation gate is open', async () => {
    const { clock, phone } = fakeNative();
    const app = await startApp('android', '', {
      loadPhone: () => phone, clock, sleep: virtualSleep(clock), automation: true,
      initialUrl: async () => 'wisesip://launch?accounts=1011:test1011&server=10.0.2.2&port=5070&auto-register=1&script=wait=3',
    });
    await app.scriptDone;
    expect(toViewState(app.model).accounts.map((a) => a.label)).toEqual(['1011@10.0.2.2']);
  });

  it('honours them in a release build whose environment carries the automation flag', async () => {
    const previous = (globalThis as { __DEV__?: boolean }).__DEV__;
    const flag = process.env.EXPO_PUBLIC_WISESIP_AUTOMATION;
    (globalThis as { __DEV__?: boolean }).__DEV__ = false;
    process.env.EXPO_PUBLIC_WISESIP_AUTOMATION = '1';
    try {
      const { clock, phone } = fakeNative();
      const app = await startApp('android', '', {
        loadPhone: () => phone, clock, sleep: virtualSleep(clock), openStore: emptyStore,
        initialUrl: async () => 'wisesip://launch?accounts=1011:test1011&server=10.0.2.2&port=5070&auto-register=1',
      });
      await app.scriptDone;
      expect(toViewState(app.model).accounts.map((a) => a.label)).toEqual(['1011@10.0.2.2']);
    } finally {
      (globalThis as { __DEV__?: boolean }).__DEV__ = previous;
      if (flag === undefined) delete process.env.EXPO_PUBLIC_WISESIP_AUTOMATION;
      else process.env.EXPO_PUBLIC_WISESIP_AUTOMATION = flag;
    }
  });

  it('reads the gate from the build when the app is started without an override', async () => {
    const previous = (globalThis as { __DEV__?: boolean }).__DEV__;
    const flag = process.env.EXPO_PUBLIC_WISESIP_AUTOMATION;
    (globalThis as { __DEV__?: boolean }).__DEV__ = false;
    delete process.env.EXPO_PUBLIC_WISESIP_AUTOMATION; // the verify script exports it
    try {
      const { clock, phone } = fakeNative();
      const app = await startApp('android', '', {
        loadPhone: () => phone, clock, sleep: virtualSleep(clock), openStore: emptyStore,
        initialUrl: async () => 'wisesip://launch?accounts=1011:test1011&server=10.0.2.2&port=5070&auto-register=1',
      });
      await app.scriptDone;
      expect(toViewState(app.model).accounts).toEqual([]);
    } finally {
      (globalThis as { __DEV__?: boolean }).__DEV__ = previous;
      if (flag !== undefined) process.env.EXPO_PUBLIC_WISESIP_AUTOMATION = flag;
    }
  });
});

describe('the remote video view in an automation build', () => {
  it('says EXPO_VIDEO frames=<n> for the pictures its native view reports', () => {
    const log = jest.spyOn(console, 'log').mockImplementation(() => undefined);
    const { Remote } = loadVideoViews(true);
    const element = (Remote as unknown as (p: object) => { props: { onFrameCount: (n: number) => void; callId: string } })({ callId: 'c1' });
    element.props.onFrameCount(41);
    const lines = log.mock.calls.map(([line]) => String(line));
    log.mockRestore();
    expect(element.props.callId).toBe('c1');
    expect(lines).toEqual(['EXPO_VIDEO frames=41']);
  });

  it('is the plain native view, counting nothing, in a build without automation', () => {
    const { Remote } = loadVideoViews(false);
    expect(Remote.name).toBe('RemoteView');
  });
});
