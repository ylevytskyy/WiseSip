import { createPhone, type NativeWiseSip, type NativeWiseSipMessaging } from '../phone';
import { MessageFailure, PhoneException, type PhoneEvent } from '../types';

type Listener = (payload: any) => void;

/** A fake of the native module (the system boundary) with the messaging functions; each one can be made to reject. */
function fakeNative() {
  const listeners = new Map<string, Set<Listener>>();
  const calls: Array<[string, unknown[]]> = [];
  const rejections = new Map<string, unknown>();
  const results = new Map<string, unknown>();
  const fn = (name: string) => async (...a: unknown[]) => {
    calls.push([name, a]);
    if (rejections.has(name)) throw rejections.get(name);
    return results.get(name);
  };
  const native = {
    addWithEndToEnd: fn('addWithEndToEnd'),
    sendText: fn('sendText'),
    acceptIdentity: fn('acceptIdentity'),
    rejectIdentity: fn('rejectIdentity'),
    safetyNumber: fn('safetyNumber'),
    forgetEndToEnd: fn('forgetEndToEnd'),
    addListener: (name: string, listener: Listener) => {
      if (!listeners.has(name)) listeners.set(name, new Set());
      listeners.get(name)!.add(listener);
      return { remove: () => void listeners.get(name)!.delete(listener) };
    },
  } as unknown as NativeWiseSip & NativeWiseSipMessaging;
  return { native, calls, rejections, results, emit: (name: string, p: unknown) => listeners.get(name)?.forEach((l) => l(p)) };
}

function messageEvents(f: ReturnType<typeof fakeNative>, payloads: unknown[]): PhoneEvent[] {
  const seen: PhoneEvent[] = [];
  createPhone(f.native).subscribe((e) => seen.push(e));
  payloads.forEach((p) => f.emit('onMessageEvent', p));
  return seen;
}

describe('message events', () => {
  it('maps a received event, plain and encrypted', () => {
    const seen = messageEvents(fakeNative(), [
      { phone: '1221@h', kind: 'received', from: '1222', text: 'привіт 👋', encrypted: false },
      { phone: '1221@h', kind: 'received', from: '1222', text: 'secret', encrypted: true },
    ]);
    expect(seen).toEqual([
      { type: 'message', account: '1221@h', message: { kind: 'received', from: '1222', text: 'привіт 👋', encrypted: false } },
      { type: 'message', account: '1221@h', message: { kind: 'received', from: '1222', text: 'secret', encrypted: true } },
    ]);
  });

  it('maps a delivered event to the message id', () => {
    const seen = messageEvents(fakeNative(), [{ phone: '1221@h', kind: 'delivered', id: '1221@h/7' }]);
    expect(seen).toEqual([{ type: 'message', account: '1221@h', message: { kind: 'delivered', id: '1221@h/7' } }]);
  });

  it('maps trusted and keyChanged events with the peer and the safety number', () => {
    const seen = messageEvents(fakeNative(), [
      { phone: 'a@h', kind: 'trusted', peer: '1222', safetyNumber: '11111 22222' },
      { phone: 'a@h', kind: 'keyChanged', peer: '1222', safetyNumber: '33333 44444' },
    ]);
    expect(seen.map((e) => (e as Extract<PhoneEvent, { type: 'message' }>).message)).toEqual([
      { kind: 'trusted', peer: '1222', safetyNumber: '11111 22222' },
      { kind: 'keyChanged', peer: '1222', safetyNumber: '33333 44444' },
    ]);
  });

  it('maps undecryptable and stateSaveFailed events', () => {
    const seen = messageEvents(fakeNative(), [
      { phone: 'a@h', kind: 'undecryptable', peer: '1222' },
      { phone: 'a@h', kind: 'stateSaveFailed' },
    ]);
    expect(seen.map((e) => (e as Extract<PhoneEvent, { type: 'message' }>).message)).toEqual([
      { kind: 'undecryptable', peer: '1222' },
      { kind: 'stateSaveFailed' },
    ]);
  });

  it('stops delivering message events after unsubscribe', () => {
    const f = fakeNative();
    const seen: PhoneEvent[] = [];
    const off = createPhone(f.native).subscribe((e) => seen.push(e));
    off();
    f.emit('onMessageEvent', { phone: 'a@h', kind: 'stateSaveFailed' });
    expect(seen).toEqual([]);
  });
});

describe('messaging commands', () => {
  const account = { user: '1221', password: 'test1221', domain: 'h', port: 5071, transport: 'tls' as const, outboundProxy: null, caFile: '/ca.pem' };

  it('addWithEndToEnd passes the account and namespace and returns the phone and newIdentity', async () => {
    const f = fakeNative();
    f.results.set('addWithEndToEnd', { phone: '1221@h', newIdentity: true });
    expect(await createPhone(f.native).addWithEndToEnd(account, 'org.wisesip.messenger')).toEqual({ phone: '1221@h', newIdentity: true });
    expect(f.calls).toEqual([['addWithEndToEnd', [account, 'org.wisesip.messenger']]]);
  });

  it('addWithEndToEnd passes the encryption settings as they are', async () => {
    const f = fakeNative();
    const encrypted = { ...account, mediaEncryption: 'required' as const, keyExchange: 'dtls' as const };
    f.results.set('addWithEndToEnd', { phone: '1221@h', newIdentity: false });
    await createPhone(f.native).addWithEndToEnd(encrypted, 'ns');
    expect(f.calls).toEqual([['addWithEndToEnd', [encrypted, 'ns']]]);
  });

  it('addWithEndToEnd turns a native stateUnreadable rejection into PhoneException', async () => {
    const f = fakeNative();
    f.rejections.set('addWithEndToEnd', { code: 'stateUnreadable' });
    await expect(createPhone(f.native).addWithEndToEnd(account, 'ns')).rejects.toEqual(new PhoneException('stateUnreadable'));
  });

  it('addWithEndToEnd turns a native stateFileLocked rejection into PhoneException', async () => {
    const f = fakeNative();
    f.rejections.set('addWithEndToEnd', { code: 'stateFileLocked' });
    await expect(createPhone(f.native).addWithEndToEnd(account, 'ns')).rejects.toEqual(new PhoneException('stateFileLocked'));
  });

  it('sendText returns the message id', async () => {
    const f = fakeNative();
    f.results.set('sendText', '1221@h/9');
    expect(await createPhone(f.native).sendText('1221@h', '1222', 'привіт')).toBe('1221@h/9');
    expect(f.calls).toEqual([['sendText', ['1221@h', '1222', 'привіт']]]);
  });

  // Expo passes only `code` and `message` of a native error to JS, so a failed send resolves with `failure` instead.
  it('sendText turns a resolved failure with status and reason into MessageFailure', async () => {
    const f = fakeNative();
    f.results.set('sendText', { failure: { status: 404, reason: 'Not Found' } });
    const err = await createPhone(f.native).sendText('a@h', 'x', 't').catch((e) => e);
    expect(err).toBeInstanceOf(MessageFailure);
    expect(err).toMatchObject({ status: 404, reason: 'Not Found' });
  });

  it('sendText turns a resolved failure without status into MessageFailure with no status', async () => {
    const f = fakeNative();
    f.results.set('sendText', { failure: { reason: 'the phone stopped' } });
    const err = await createPhone(f.native).sendText('a@h', 'x', 't').catch((e) => e);
    expect(err).toBeInstanceOf(MessageFailure);
    expect(err.status).toBeUndefined();
    expect(err.reason).toBe('the phone stopped');
  });

  it('sendText turns a PhoneError code into PhoneException', async () => {
    const f = fakeNative();
    f.rejections.set('sendText', { code: 'wrongState' });
    await expect(createPhone(f.native).sendText('a@h', 'x', 't')).rejects.toEqual(new PhoneException('wrongState'));
  });

  it('acceptIdentity, rejectIdentity, safetyNumber and forgetEndToEnd reach the native module', async () => {
    const f = fakeNative();
    f.results.set('safetyNumber', '12345 67890');
    const phone = createPhone(f.native);
    await phone.acceptIdentity('a@h', '1222', '12345 67890');
    await phone.rejectIdentity('a@h', '1222', '12345 67890');
    expect(await phone.safetyNumber('a@h', '1222')).toBe('12345 67890');
    await phone.forgetEndToEnd('ns', '1221');
    expect(f.calls).toEqual([
      ['acceptIdentity', ['a@h', '1222', '12345 67890']],
      ['rejectIdentity', ['a@h', '1222', '12345 67890']],
      ['safetyNumber', ['a@h', '1222']],
      ['forgetEndToEnd', ['ns', '1221']],
    ]);
  });

  it('safetyNumber is null when native has none', async () => {
    const f = fakeNative();
    f.results.set('safetyNumber', undefined);
    expect(await createPhone(f.native).safetyNumber('a@h', '1222')).toBeNull();
  });
});
