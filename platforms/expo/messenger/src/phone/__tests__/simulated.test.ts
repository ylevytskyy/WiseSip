// The messenger's simulated phone: the JS surface of wisesip-expo (`WiseSipPhone & WiseSipMessaging`) with no network, on
// an injected clock and scheduler, so the web build and Jest run the app on it.
import { type Account, type CallInfo, PhoneException, type PhoneEvent } from 'wisesip-expo/src/types';

import { ManualTime, SimulatedPhone } from '../simulated';

const account = (user: string): Account => ({
  user, password: `test${user}`, domain: 'sim.test', port: 5061, transport: 'tls', outboundProxy: null,
});

interface Rig {
  time: ManualTime;
  phone: SimulatedPhone;
  events: PhoneEvent[];
}

async function rig(...users: string[]): Promise<Rig> {
  const time = new ManualTime(1_000);
  const phone = new SimulatedPhone({ now: time.now, schedule: time.schedule });
  const events: PhoneEvent[] = [];
  phone.subscribe((event) => events.push(event));
  await phone.createAccounts({ media: 'synthetic' });
  for (const user of users) await phone.addWithEndToEnd(account(user), 'ns');
  time.advance(1_000);
  events.length = 0;
  return { time, phone, events };
}

const messages = (events: PhoneEvent[]) =>
  events.flatMap((e) => (e.type === 'message' ? [{ account: e.account, ...e.message }] : []));
const callStates = (events: PhoneEvent[]) =>
  events.flatMap((e) => (e.type === 'call' || e.type === 'incoming'
    ? [`${e.type} ${e.account} ${e.call.state}${e.call.end ? ` ${e.call.end.kind}` : ''}`] : []));
const refusal = (code: string) => new PhoneException(code as never);

describe('SimulatedPhone accounts', () => {
  it('registers an added account after a moment, without a registering event', async () => {
    const { time, phone, events } = await rig();
    await expect(phone.addWithEndToEnd(account('1221'), 'ns')).resolves.toEqual({ phone: '1221@sim.test', newIdentity: false });
    expect(events).toEqual([]);
    time.advance(1_000);
    expect(events).toEqual([
      { type: 'registration', account: '1221@sim.test', registration: { kind: 'registered', expires: 3600 } },
    ]);
  });

  it('refuses commands before the Accounts is made and after it stopped', async () => {
    const phone = new SimulatedPhone({ schedule: new ManualTime().schedule });
    await expect(phone.add(account('1221'))).rejects.toEqual(refusal('stopped'));
    await phone.createAccounts({ media: 'synthetic' });
    await expect(phone.createAccounts({ media: 'synthetic' })).rejects.toEqual(refusal('invalidArgument'));
    await expect(phone.stop()).resolves.toBeNull();
    await expect(phone.list()).rejects.toEqual(refusal('stopped'));
  });

  it('refuses a second add of the same account', async () => {
    const { phone } = await rig('1221');
    await expect(phone.add(account('1221'))).rejects.toEqual(refusal('invalidArgument'));
    await expect(phone.list()).resolves.toEqual([account('1221')]);
  });

  it('stops a removed phone: its calls end with phoneStopped, then its registration stops', async () => {
    const { time, phone, events } = await rig('1221');
    phone.ring('1212', '1221', false);
    time.advance(0);
    events.length = 0;
    await phone.remove('1221@sim.test');
    time.advance(0);
    expect(events.map((e) => e.type)).toEqual(['call', 'registration']);
    expect(callStates(events)).toEqual(['call 1221@sim.test ended phoneStopped']);
    await expect(phone.list()).resolves.toEqual([]);
  });
});

describe('SimulatedPhone texts', () => {
  it('lets two accounts exchange texts: received, trusted, delivered in order', async () => {
    const { time, phone, events } = await rig('1221', '1222');
    const id = await phone.sendText('1221@sim.test', '1222', 'привіт 👋');
    time.advance(1_000);
    const [number] = messages(events).filter((m) => m.kind === 'trusted').map((m) => (m as { safetyNumber: string }).safetyNumber);
    expect(id).toMatch(/^1221@sim\.test\/\d+$/);
    expect(messages(events)).toEqual([
      { account: '1222@sim.test', kind: 'received', from: 'sip:1221@sim.test', text: 'привіт 👋', encrypted: true },
      { account: '1222@sim.test', kind: 'trusted', peer: 'sip:1221@sim.test', safetyNumber: number },
      { account: '1221@sim.test', kind: 'trusted', peer: 'sip:1222@sim.test', safetyNumber: number },
      { account: '1221@sim.test', kind: 'delivered', id },
    ]);
    events.length = 0;
    const reply = await phone.sendText('1222@sim.test', 'sip:1221@sim.test', 'hi');
    time.advance(1_000);
    expect(messages(events).map((m) => m.kind)).toEqual(['received', 'delivered']);
    expect(messages(events)[1]).toEqual({ account: '1222@sim.test', kind: 'delivered', id: reply });
  });

  it('gives both ends the same safety number, none before they talked', async () => {
    const { time, phone } = await rig('1221', '1222');
    await expect(phone.safetyNumber('1221@sim.test', '1222')).resolves.toBeNull();
    await phone.sendText('1221@sim.test', '1222', 'hi');
    time.advance(1_000);
    const number = await phone.safetyNumber('1221@sim.test', '1222');
    expect(number).toMatch(/^(\d{5} ){11}\d{5}$/);
    await expect(phone.safetyNumber('1222@sim.test', 'sip:1221@sim.test')).resolves.toBe(number);
  });

  it('blocks sends to a re-keyed peer until its new identity is accepted', async () => {
    const { time, phone, events } = await rig('1221', '1222');
    await phone.sendText('1221@sim.test', '1222', 'one');
    time.advance(1_000);
    const old = await phone.safetyNumber('1221@sim.test', '1222');
    phone.rekey('1222');
    events.length = 0;
    await expect(phone.sendText('1221@sim.test', '1222', 'two')).rejects.toEqual(refusal('wrongState'));
    time.advance(1_000);
    const changed = messages(events);
    expect(changed).toEqual([{ account: '1221@sim.test', kind: 'keyChanged', peer: 'sip:1222@sim.test', safetyNumber: expect.any(String) }]);
    const number = (changed[0] as { safetyNumber: string }).safetyNumber;
    expect(number).not.toBe(old);
    await expect(phone.sendText('1221@sim.test', '1222', 'three')).rejects.toEqual(refusal('wrongState'));
    await expect(phone.acceptIdentity('1221@sim.test', '1222', old!)).rejects.toEqual(refusal('invalidArgument'));
    await phone.acceptIdentity('1221@sim.test', '1222', number);
    events.length = 0;
    const id = await phone.sendText('1221@sim.test', '1222', 'four');
    time.advance(1_000);
    expect(messages(events).filter((m) => m.account === '1221@sim.test')).toEqual([{ account: '1221@sim.test', kind: 'delivered', id }]);
  });

  it('tells a text from a re-keyed peer as received, then its key change', async () => {
    const { time, phone, events } = await rig('1221');
    phone.receiveText('1212', '1221', 'hello');
    phone.rekey('1212');
    phone.receiveText('1212', '1221', 'new phone');
    time.advance(1_000);
    expect(messages(events).map((m) => m.kind)).toEqual(['received', 'trusted', 'received', 'keyChanged']);
  });

  it('keeps the old identity after a rejection, so sends stay blocked', async () => {
    const { time, phone, events } = await rig('1221');
    phone.receiveText('1212', '1221', 'hello');
    phone.rekey('1212');
    phone.receiveText('1212', '1221', 'new phone');
    time.advance(1_000);
    const number = (messages(events)[3] as { safetyNumber: string }).safetyNumber;
    await phone.rejectIdentity('1221@sim.test', '1212', number);
    await expect(phone.rejectIdentity('1221@sim.test', '1212', number)).rejects.toEqual(refusal('invalidArgument'));
    await expect(phone.sendText('1221@sim.test', '1212', 'still you?')).rejects.toEqual(refusal('wrongState'));
  });

  it('gives an account added again after its key was forgotten a new identity', async () => {
    const { time, phone, events } = await rig('1221', '1222');
    await phone.sendText('1221@sim.test', '1222', 'one');
    time.advance(1_000);
    await phone.remove('1222@sim.test');
    await phone.forgetEndToEnd('ns', '1222');
    await phone.addWithEndToEnd(account('1222'), 'ns');
    time.advance(1_000);
    events.length = 0;
    await phone.sendText('1222@sim.test', '1221', 'new key');
    time.advance(1_000);
    expect(messages(events).filter((m) => m.account === '1221@sim.test').map((m) => m.kind)).toEqual(['received', 'keyChanged']);
  });

  it('delivers a text to a simulated peer outside the phone', async () => {
    const { time, phone, events } = await rig('1221');
    const id = await phone.sendText('1221@sim.test', '1212', 'hi Alex');
    time.advance(1_000);
    expect(messages(events).map((m) => m.kind)).toEqual(['trusted', 'delivered']);
    expect(messages(events)[1]).toEqual({ account: '1221@sim.test', kind: 'delivered', id });
  });

  it('brings a plain text and an undecryptable one from a simulated peer', async () => {
    const { time, phone, events } = await rig('1221');
    phone.receiveText('1213', '1221', 'plain', { encrypted: false });
    phone.undecryptable('1214', '1221');
    time.advance(1_000);
    expect(messages(events)).toEqual([
      { account: '1221@sim.test', kind: 'received', from: 'sip:1213@sim.test', text: 'plain', encrypted: false },
      { account: '1221@sim.test', kind: 'undecryptable', peer: 'sip:1214@sim.test' },
    ]);
  });

  it('refuses an empty text and one over 548 UTF-8 bytes', async () => {
    const { phone } = await rig('1221');
    await expect(phone.sendText('1221@sim.test', '1212', '')).rejects.toEqual(refusal('invalidArgument'));
    await expect(phone.sendText('1221@sim.test', '1212', 'я'.repeat(275))).rejects.toEqual(refusal('invalidArgument'));
    await expect(phone.sendText('1221@sim.test', '1212', 'я'.repeat(274))).resolves.toEqual(expect.any(String));
  });

  it('refuses a send before the account registered', async () => {
    const { phone } = await rig();
    await phone.addWithEndToEnd(account('1221'), 'ns');
    await expect(phone.sendText('1221@sim.test', '1212', 'hi')).rejects.toEqual(refusal('notRegistered'));
  });
});

describe('SimulatedPhone calls', () => {
  it('rings an incoming call, answers it and ends it when the far end hangs up', async () => {
    const { time, phone, events } = await rig('1221');
    const id = phone.ring('1212', '1221', true);
    time.advance(0);
    await phone.answer(id!, true);
    time.advance(0);
    phone.farEndHangUp();
    time.advance(0);
    expect(callStates(events)).toEqual([
      'incoming 1221@sim.test incoming', 'call 1221@sim.test active', 'call 1221@sim.test ended remoteHangup',
    ]);
    const first = (events[0] as { call: CallInfo }).call;
    expect(first).toMatchObject({ id, direction: 'incoming', remote: 'sip:1212@sim.test', hasVideo: true });
    await expect(phone.calls()).resolves.toEqual([]);
  });

  it('dials a simulated peer: calling, ringing, then answered; hanging up ends it', async () => {
    const { time, phone, events } = await rig('1221');
    const id = await phone.startCall('1221@sim.test', '1212', false);
    time.advance(5_000);
    await phone.hangUp(id);
    time.advance(0);
    expect(callStates(events)).toEqual([
      'call 1221@sim.test calling', 'call 1221@sim.test ringing', 'call 1221@sim.test active',
      'call 1221@sim.test ended localHangup',
    ]);
  });

  it('connects two of its accounts: the callee rings, answers, and the caller hangs up', async () => {
    const { time, phone, events } = await rig('1221', '1222');
    await phone.startCall('1221@sim.test', '1222', true);
    time.advance(1_000);
    const incoming = events.find((e) => e.type === 'incoming') as { call: CallInfo };
    expect(incoming.call.remote).toBe('sip:1221@sim.test');
    await phone.answer(incoming.call.id, false);
    time.advance(0);
    const [caller] = await phone.calls();
    await phone.hangUp(caller.id);
    time.advance(0);
    expect(callStates(events)).toEqual([
      'call 1221@sim.test calling', 'incoming 1222@sim.test incoming', 'call 1221@sim.test ringing',
      'call 1222@sim.test active', 'call 1221@sim.test active',
      'call 1221@sim.test ended localHangup', 'call 1222@sim.test ended remoteHangup',
    ]);
  });

  it('declines a ringing call: the callee ends localDeclined, the caller declined', async () => {
    const { time, phone, events } = await rig('1221', '1222');
    await phone.startCall('1221@sim.test', '1222', false);
    time.advance(1_000);
    const incoming = events.find((e) => e.type === 'incoming') as { call: CallInfo };
    await phone.decline(incoming.call.id);
    time.advance(0);
    expect(callStates(events).slice(-2)).toEqual(['call 1222@sim.test ended localDeclined', 'call 1221@sim.test ended declined']);
  });

  it('has one call at a time: a second dial is busy and a second ring is not made', async () => {
    const { time, phone } = await rig('1221', '1222');
    await phone.startCall('1221@sim.test', '1212', false);
    time.advance(0);
    await expect(phone.startCall('1222@sim.test', '1213', false)).rejects.toEqual(refusal('busy'));
    expect(phone.ring('1213', '1222', false)).toBeNull();
  });

  it('refuses commands for a call that is not there', async () => {
    const { phone } = await rig('1221');
    await expect(phone.answer('1221@sim.test/9', false)).rejects.toEqual(refusal('noSuchCall'));
    await expect(phone.hangUp('1221@sim.test/9')).rejects.toEqual(refusal('noSuchCall'));
  });
});
