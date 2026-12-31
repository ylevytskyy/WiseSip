// How the app starts (src/model/startApp.ts): the model over the phone; then, given automation options, the automation
// runner drives the start (saved accounts, the launch account, the seed, the script), else the saved accounts start.
import { ShotAcks } from '../../automation/runner';
import { AccountService } from '../../kit/accountService';
import { defaultLaunchOptions, type LaunchOptions, parseLaunchQuery } from '../../kit/launchOptions';
import { MemoryChatStore } from '../../kit/memoryStore';
import { ScreenRoute } from '../../kit/screenRoute';
import { MemorySecrets } from '../../kit/secrets';
import { ManualTime, SimulatedPhone } from '../../phone/simulated';
import { hasAutomation, startApp } from '../startApp';

const NOW = 1_800_000_000_000;

function rig(launch: LaunchOptions = defaultLaunchOptions()) {
  const time = new ManualTime(NOW);
  const phone = new SimulatedPhone({ now: time.now, schedule: time.schedule });
  const store = new MemoryChatStore();
  const secrets = new MemorySecrets();
  const lines: string[] = [];
  const start = () =>
    startApp({
      launch, phone, store, secrets, namespace: 'ns', dataDirectory: '/data', now: time.now,
      route: new ScreenRoute(), acks: new ShotAcks(), time: { now: time.now, schedule: time.schedule },
      emit: (line) => lines.push(line),
    });
  return { time, phone, store, secrets, lines, start };
}

async function pass(time: ManualTime, ms = 0): Promise<void> {
  time.advance(ms);
  for (let i = 0; i < 50; i += 1) {
    await Promise.resolve();
    time.advance(0);
  }
}

/** Moves the simulated time on until `done` resolves (the runner polls on that clock), at most a minute. */
async function finish(time: ManualTime, done: Promise<void>): Promise<void> {
  let over = false;
  void done.then(() => (over = true));
  for (let ms = 0; !over && ms < 60_000; ms += 200) await pass(time, 200);
  expect(over).toBe(true);
}

const query = (q: string) => parseLaunchQuery(q, true);

describe('hasAutomation', () => {
  it('a script, the seed, an account or a shots directory is automation', () => {
    expect(hasAutomation(query('?script=wait=1'))).toBe(true);
    expect(hasAutomation(query('?seed'))).toBe(true);
    expect(hasAutomation(query('?account=1221:pw@pbx.test:5071'))).toBe(true);
    expect(hasAutomation(query('?shots-dir=/tmp/shots'))).toBe(true);
  });

  it('no options, or only the look of the app, is not', () => {
    expect(hasAutomation(defaultLaunchOptions())).toBe(false);
    expect(hasAutomation(query('?appearance=dark&lang=uk'))).toBe(false);
  });
});

describe('startApp', () => {
  it.each(['', '&script=wait=1'])('the encryption of the launch is that of the saved accounts too (%s)', async (more) => {
    const r = rig(query(`?media-encryption=required&key-exchange=dtls${more}`));
    r.store.saveProfile(AccountService.newProfile('1221', 'sim.test'));
    await r.secrets.setPassword('test1221', '1221');
    const add = jest.spyOn(r.phone, 'addWithEndToEnd');
    await r.start();
    await pass(r.time, 1_000);
    expect(add.mock.calls.map(([a]) => [a.user, a.mediaEncryption, a.keyExchange])).toEqual([['1221', 'required', 'dtls']]);
  });

  it.each(['', '&script=wait=1'])('the saved accounts follow network changes when the launch says so (%s)', async (more) => {
    const r = rig(query(`?follow-network=1${more}`));
    r.store.saveProfile(AccountService.newProfile('1221', 'sim.test'));
    await r.secrets.setPassword('test1221', '1221');
    const add = jest.spyOn(r.phone, 'addWithEndToEnd').mockResolvedValue({ phone: '1221@sim.test', newIdentity: false });
    await r.start();
    await pass(r.time, 1_000);
    expect(add.mock.calls.map(([a]) => a.followsNetworkChanges)).toEqual([true]);
  });

  it.each(['', '&script=wait=1'])('the ICE of the launch and its TURN server are those of the saved accounts too (%s)', async (more) => {
    const r = rig(query(`?ice=relayOnly&turn=anna:turn-word@192.0.2.7:3479${more}`));
    r.store.saveProfile(AccountService.newProfile('1221', 'sim.test'));
    await r.secrets.setPassword('test1221', '1221');
    const add = jest.spyOn(r.phone, 'addWithEndToEnd');
    await r.start();
    await pass(r.time, 1_000);
    expect(add.mock.calls.map(([a]) => [a.user, a.ice, a.iceServers])).toEqual([
      ['1221', 'relayOnly', [{ kind: 'turnUdp', host: '192.0.2.7', port: 3479, user: 'anna', password: 'turn-word' }]],
    ]);
  });

  it.each(['', '&script=wait=1'])('the TURN server that comes later is given to the running accounts (%s)', async (more) => {
    const r = rig(query(`?ice=relayOnly&turn-later=anna:turn-word@192.0.2.7:3479${more}`));
    r.store.saveProfile(AccountService.newProfile('1221', 'sim.test'));
    await r.secrets.setPassword('test1221', '1221');
    const order: unknown[] = [];
    const add = r.phone.addWithEndToEnd.bind(r.phone);
    jest.spyOn(r.phone, 'addWithEndToEnd').mockImplementation(async (account, namespace) => {
      const added = await add(account, namespace);
      order.push(['added', account.ice, account.iceServers]);
      return added;
    });
    Object.assign(r.phone, { setIceServers: async (...given: unknown[]) => void order.push(given) });
    await r.start();
    await pass(r.time, 1_000);
    expect(order).toEqual([
      ['added', 'relayOnly', undefined],
      ['1221@sim.test', [{ kind: 'turnUdp', host: '192.0.2.7', port: 3479, user: 'anna', password: 'turn-word' }]],
    ]);
  });

  it('a plain launch starts the saved accounts and makes no runner', async () => {
    const r = rig();
    r.store.saveProfile(AccountService.newProfile('1221', 'sim.test'));
    await r.secrets.setPassword('test1221', '1221');
    const { model, runner } = await r.start();
    await pass(r.time, 1_000);
    expect(runner).toBeNull();
    expect(model.accounts.status('1221')).toEqual({ kind: 'registered' });
    expect(r.lines).toEqual([]);
    await model.stop();
  });

  it('a launch account is started by the runner as a TLS profile on its host and port', async () => {
    const r = rig(query('?account=1221:test1221@pbx.test:5071'));
    const { model, runner, done } = await r.start();
    await finish(r.time, done);
    expect(runner).not.toBeNull();
    expect(r.lines).toEqual(['MESSENGER started 1221', 'MESSENGER registered 1221', 'MESSENGER chats count=0']);
    expect(r.store.profiles()).toEqual([
      { user: '1221', domain: 'pbx.test', port: 5071, transportRaw: 'tls', caFileName: null, registers: true, profileName: '' },
    ]);
    expect(model.accounts.status('1221')).toEqual({ kind: 'registered' });
    await model.stop();
  });

  it('with automation the saved accounts start once, through the runner', async () => {
    const r = rig(query('?seed'));
    r.store.saveProfile(AccountService.newProfile('1222', 'sim.test'));
    await r.secrets.setPassword('test1222', '1222');
    const { model, done } = await r.start();
    await finish(r.time, done);
    expect(model.accounts.status('1222')).toEqual({ kind: 'registered' });
    expect(r.lines.filter((l) => l.startsWith('MESSENGER registered'))).toEqual(['MESSENGER registered 1222']);
    await model.stop();
  });

  it('seed fills the store with the sample chats of the launch account', async () => {
    const r = rig(query('?account=1221:pw@pbx.test:5071&seed'));
    const { model, done } = await r.start();
    await finish(r.time, done);
    expect(r.store.chats('').map((c) => [c.accountUser, c.peer, c.name])).toEqual([
      ['1221', '1212', 'Alex'], ['1221', '1213', 'Sam'], ['1221', '1214', 'Robin'],
    ]);
    expect(r.store.calls()).toHaveLength(4);
    await model.stop();
  });

  it('the runner is handed the CA importer and the profile names the stored file', async () => {
    const time = new ManualTime(NOW);
    const phone = new SimulatedPhone({ now: time.now, schedule: time.schedule });
    const store = new MemoryChatStore();
    const imported: (string | undefined)[] = [];
    const { model, done } = await startApp({
      launch: query('?account=1221:pw@pbx.test:5071&ca-file=/certs/ca.pem'), phone, store, secrets: new MemorySecrets(),
      namespace: 'ns', dataDirectory: '/data', now: time.now, route: new ScreenRoute(), acks: new ShotAcks(),
      time: { now: time.now, schedule: time.schedule }, emit: () => undefined,
      importCA: async (options) => {
        imported.push(options.caFile);
        return 'ca.pem';
      },
    });
    await finish(time, done);
    expect(imported).toEqual(['/certs/ca.pem']);
    expect(store.profiles()[0].caFileName).toBe('ca.pem');
    await model.stop();
  });

  it('a relaunch keeps the CA the stored account imported, so the account registers once (as the Swift runner)', async () => {
    const time = new ManualTime(NOW);
    const phone = new SimulatedPhone({ now: time.now, schedule: time.schedule });
    const store = new MemoryChatStore();
    const secrets = new MemorySecrets();
    const imported: string[] = [];
    let copies = 0;
    const launch = () => {
      const lines: string[] = [];
      const started = startApp({
        launch: query('?account=1221:pw@pbx.test:5071&ca-file=/certs/ca.pem'), phone, store, secrets,
        namespace: 'ns', dataDirectory: '/data', now: time.now, route: new ScreenRoute(), acks: new ShotAcks(),
        time: { now: time.now, schedule: time.schedule }, emit: (line) => lines.push(line),
        importCA: async () => {
          copies += 1;
          const name = copies === 1 ? 'ca.pem' : `ca ${copies}.pem`;
          imported.push(name);
          return name;
        },
      });
      return { lines, started };
    };
    const first = launch();
    const one = await first.started;
    await finish(time, one.done);
    await one.model.stop();

    const second = launch();
    const two = await second.started;
    await finish(time, two.done);
    expect(imported).toEqual(['ca.pem']);
    expect(store.profiles()[0].caFileName).toBe('ca.pem');
    expect(second.lines.filter((l) => l.startsWith('MESSENGER registered'))).toEqual(['MESSENGER registered 1221']);
    await two.model.stop();
  });
});
