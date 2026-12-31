// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/LaunchOptionsTests.swift (case names kept).
// Swift reads `--name value` arguments; here the same options arrive as a query (`wisesip-messenger://launch?name=value`,
// the web query) or as iOS launch arguments (`-name value`, read by name). The three AutomationLine cases of that file
// belong to slice 3.8 (src/automation/lines.ts: the SHA-256 fingerprint lives there).
import {
  LaunchOptionsError,
  defaultLaunchOptions,
  isEmpty,
  parseLaunchQuery,
  parseNativeLaunch,
  secureStoreService,
  type LaunchOptions,
  type ScriptStep,
} from '../launchOptions';

const q = (pairs: Record<string, string>): string =>
  '?' + Object.entries(pairs).map(([k, v]) => `${k}=${encodeURIComponent(v)}`).join('&');
const parse = (query: string): LaunchOptions => parseLaunchQuery(query, true);
const rejection = (query: string): LaunchOptionsError | null => {
  try {
    parse(query);
    return null;
  } catch (error) {
    return error instanceof LaunchOptionsError ? error : null;
  }
};
const shape = (e: LaunchOptionsError | null) => e && { kind: e.kind, option: e.option, position: e.position };

describe('LaunchOptions', () => {
  it('everyOptionIsRead', () => {
    const options = parse(
      q({
        'data-dir': '/tmp/run-1', account: '1211:test1211@127.0.0.1:5071', transport: 'tls', 'ca-file': '/tmp/ca.pem',
        'media-encryption': 'required', 'key-exchange': 'dtls', ice: 'relayOnly', turn: 'anna:turn-word@192.0.2.7:3479',
        'turn-later': 'bob:later-word@192.0.2.8:3480', 'follow-network': '1', synthetic: '1', appearance: 'dark', lang: 'uk',
      }),
    );
    expect(options.dataDir).toBe('/tmp/run-1');
    expect(options.account?.user).toBe('1211');
    expect(options.account?.password).toBe('test1211');
    expect(options.account?.host).toBe('127.0.0.1');
    expect(options.account?.port).toBe(5071);
    expect(options.transport).toBe('tls');
    expect([options.mediaEncryption, options.keyExchange]).toEqual(['required', 'dtls']);
    expect(options.ice).toBe('relayOnly');
    expect([options.turn?.user, options.turn?.password, options.turn?.host, options.turn?.port]).toEqual(['anna', 'turn-word', '192.0.2.7', 3479]);
    const later = options.turnLater;
    expect([later?.user, later?.password, later?.host, later?.port]).toEqual(['bob', 'later-word', '192.0.2.8', 3480]);
    expect(options.followNetwork).toBe(true);
    expect(options.caFile).toBe('/tmp/ca.pem');
    expect(options.synthetic).toBe(true);
    expect(options.appearance).toBe('dark');
    expect(options.lang).toBe('uk');
  });

  it('noArgumentsGiveEmptyOptions', () => {
    expect(parse('')).toEqual(defaultLaunchOptions());
    expect(isEmpty(parse('?'))).toBe(true);
    expect(isEmpty(parse('?synthetic'))).toBe(false);
    expect(isEmpty(parse('?ice=on'))).toBe(false);
    expect(isEmpty(parse('?follow-network'))).toBe(false);
    expect(isEmpty(parse(q({ turn: 'anna:pw@192.0.2.7:3478' })))).toBe(false);
    expect(isEmpty(parse(q({ 'turn-later': 'anna:pw@192.0.2.7:3478' })))).toBe(false);
    expect(isEmpty(parse('wisesip-messenger://launch'))).toBe(true);
  });

  it('aPasswordMayHoldColonsAndAtSigns', () => {
    // The host and port are what follows the LAST at sign; the user is what precedes the FIRST colon.
    const account = parse(q({ account: 'u:p@ss:w@rd@pbx.example:5061' })).account!;
    expect([account.user, account.password, account.host, account.port]).toEqual(['u', 'p@ss:w@rd', 'pbx.example', 5061]);
  });

  it.each([
    ['media-encryption', 'on'], ['key-exchange', 'zrtp'], ['ice', 'relay-only'], ['turn', 'anna@192.0.2.7:3478'],
    ['turn-later', 'anna@192.0.2.7:3478'],
    ['transport', 'ws'], ['appearance', 'sepia'], ['lang', 'fr'], ['account', 'nopassword@host:1'], ['account', 'u:p@host:0'],
    ['account', 'u:p@host:70000'], ['account', 'u:p@host'], ['account', 'u:@host:5071'], ['synthetic', 'maybe'],
    ['ca-pem', 'not base64!'],
  ])('aBadValueIsRejected %s=%s', (option, value) => {
    expect(shape(rejection('?synthetic&' + q({ [option]: value }).slice(1)))).toEqual({ kind: 'badValue', option, position: undefined });
  });

  it('aMissingValueIsRejected', () => {
    expect(shape(rejection('?synthetic&data-dir'))).toMatchObject({ kind: 'missingValue', option: 'data-dir' });
    expect(shape(rejection('?synthetic&data-dir='))).toMatchObject({ kind: 'missingValue', option: 'data-dir' });
    expect(shape(rejection('?account='))).toMatchObject({ kind: 'missingValue', option: 'account' });
    expect(shape(rejection('?script='))).toMatchObject({ kind: 'missingValue', option: 'script' });
  });

  it('anUnknownOptionOrStrayArgumentIsRejected', () => {
    expect(shape(rejection('?synthetic&bogus=1'))).toMatchObject({ kind: 'unknownOption', position: 1 });
    expect(shape(rejection('?stray'))).toMatchObject({ kind: 'unknownOption', position: 0 });
  });

  it('theSystemsArgumentDomainPairsAreSkipped', () => {
    // iOS keeps every launch argument in the argument domain (Xcode adds -NSDocumentRevisionsDebugMode YES): only the
    // names the app asks for are read, so the other pairs never reach the parser.
    const args: Record<string, string> = { NSDocumentRevisionsDebugMode: 'YES', synthetic: '1', AppleLanguages: '(uk)' };
    const options = parseNativeLaunch(null, (name) => args[name], true);
    expect(options.synthetic).toBe(true);
    expect(isEmpty(parseNativeLaunch(null, (name) => ({ NSDocumentRevisionsDebugMode: 'YES' } as Record<string, string>)[name], true))).toBe(true);
  });

  it('aLaterBadAccountDoesNotKeepAnEarlierGoodOne', () => {
    expect(shape(rejection('?' + 'account=u%3Ap%40host%3A1&account=u%3Ap%40host%3A0'))).toMatchObject({ kind: 'badValue', option: 'account' });
  });

  it('aBadTransportAfterAGoodOneIsRejected', () => {
    expect(shape(rejection('?transport=tls&transport=ws'))).toMatchObject({ kind: 'badValue', option: 'transport' });
  });

  it('anErrorNeverHoldsThePassword', () => {
    const cases = [
      '?account=u%3ASECRETpw%40host', '?account=u%3ASECRETpw%40host%3A0', '?account=u%3ASECRETpw%40host%3A1&bogus', '?SECRETpw',
      '?account=u%3ASECRETpw%40host%3A1&script=SECRETpw', '?data-dir&account=u%3ASECRETpw%40h%3A1', '?SECRETpw=SECRETpw',
      '?account=u%3ASECRETpw%40host%3A1&transport=SECRETpw', '?turn=u%3ASECRETpw%40host', '?turn=u%3ASECRETpw%40host%3A1&bogus',
    ];
    for (const query of cases) {
      const error = rejection(query);
      expect(error).not.toBeNull();
      const shown = [error!.message, String(error), JSON.stringify(error), JSON.stringify({ ...error }), error!.stack ?? ''].join('|');
      expect(shown).not.toContain('SECRETpw');
    }
  });

  it('anEmptyPasswordIsRejected', () => {
    expect(shape(rejection(q({ account: 'u:@host:5071' })))).toMatchObject({ kind: 'badValue', option: 'account' });
  });

  it('theAccountNeverShowsItsPassword', () => {
    const options = parse(q({ account: '1211:SECRETpw@h:5071' }));
    const account = options.account!;
    expect(account.password).toBe('SECRETpw');
    // eslint-disable-next-line @typescript-eslint/no-require-imports -- util.inspect stands for console.log
    const inspect = (value: unknown) => require('util').inspect(value, { depth: 10, showHidden: false }) as string;
    const texts = [
      String(account), `${account}`, JSON.stringify(account), inspect(account), inspect(options), JSON.stringify(options),
      String(options), JSON.stringify({ ...account }), JSON.stringify(Object.values(account)), Object.keys(account).join(),
    ];
    for (const text of texts) expect(text).not.toContain('SECRETpw');
    expect(String(account)).toBe('1211:<password>@h:5071');
  });

  it('theScriptStepsAreReadInOrder', () => {
    const script =
      'wait=1.5,text=1212:Привіт 👋: ok,call=1212,call-audio=1213,answer,hang-up,accept-key=1212,open=1213,' +
      'screen=calls,screen=chats,screen=conversation,screen=contact,wait=0,quit';
    const expected: ScriptStep[] = [
      { kind: 'wait', seconds: 1.5 }, { kind: 'text', peer: '1212', text: 'Привіт 👋: ok' }, { kind: 'call', peer: '1212', video: true },
      { kind: 'call', peer: '1213', video: false }, { kind: 'answer' }, { kind: 'hangUp' }, { kind: 'acceptKey', peer: '1212' },
      { kind: 'open', peer: '1213' }, { kind: 'screen', screen: 'calls' }, { kind: 'screen', screen: 'chats' },
      { kind: 'screen', screen: 'conversation' }, { kind: 'screen', screen: 'contact' }, { kind: 'wait', seconds: 0 }, { kind: 'quit' },
    ];
    expect(parse(q({ script })).script).toEqual(expected);
  });

  it.each(['wait=-1', 'wait=abc', 'wait=7200', 'text=1212', 'text=:x', 'text=1212:', 'call=', 'screen=nowhere', 'dance', 'answer=1'])(
    'anUnknownOrMalformedStepRejectsTheScript %s',
    (step) => {
      expect(shape(rejection(q({ script: `wait=1,${step},quit` })))).toMatchObject({ kind: 'badScriptStep', position: 1 });
    },
  );

  it('theSeedAndTheShotsDirectoryAreRead', () => {
    const options = parse(q({ seed: '1', 'shots-dir': '/tmp/shots' }));
    expect(options.seed).toBe(true);
    expect(options.shotsDir).toBe('/tmp/shots');
    expect(parse('?synthetic').seed).toBe(false);
    expect(shape(rejection('?shots-dir'))).toMatchObject({ kind: 'missingValue', option: 'shots-dir' });
  });

  it('aScreenshotStepNamesTheShot', () => {
    expect(parse(q({ script: 'screenshot=chat-list,wait=1,screenshot=active-call' })).script).toEqual([
      { kind: 'screenshot', name: 'chat-list' }, { kind: 'wait', seconds: 1 }, { kind: 'screenshot', name: 'active-call' },
    ]);
  });

  it.each(['screenshot', 'screenshot=', 'screenshot=Chat List', 'screenshot=../x', 'screenshot=a/b'])(
    'aScreenshotNameThatIsNotAFileNameRejectsTheScript %s',
    (step) => {
      expect(shape(rejection(q({ script: `wait=1,${step}` })))).toMatchObject({ kind: 'badScriptStep', position: 1 });
    },
  );

  it.each(['wait=1,,quit', ',wait=1', 'wait=1,', 'wait=1,quit,,'])('anEmptyStepRejectsTheScript %s', (script) => {
    expect(rejection(q({ script }))).not.toBeNull();
  });

  it('anEmptyStepIsNamedByItsPosition', () => {
    expect(shape(rejection(q({ script: 'wait=1,,quit' })))).toMatchObject({ kind: 'badScriptStep', position: 1 });
  });

  it('aTypoedQuitIsNotDroppedSilently', () => {
    expect(shape(rejection(q({ script: 'wait=1,qiut' })))).toMatchObject({ kind: 'badScriptStep', position: 1 });
  });

  it('theSecureStoreServiceIsTheAppsPlusTheDataDirectorysName', () => {
    const options = parse(q({ 'data-dir': '/tmp/messenger-live-1211-ab12/' }));
    expect(secureStoreService(options)).toBe('org.wisesip.messenger.expo.messenger-live-1211-ab12');
    expect(secureStoreService(defaultLaunchOptions())).toBe('org.wisesip.messenger.expo');
    expect(secureStoreService(options, 'x')).toBe('x.messenger-live-1211-ab12');
    expect(secureStoreService(parse(q({ 'data-dir': '/' })))).toBe('org.wisesip.messenger.expo');
  });

  it('twoRunsNeverShareASecureStoreService', () => {
    const one = secureStoreService(parse(q({ 'data-dir': '/tmp/a/run-1' })), 'x');
    const two = secureStoreService(parse(q({ 'data-dir': '/tmp/a/run-2' })), 'x');
    expect(one).not.toBe(two);
  });

  // The three sources of one run.
  it('theDeepLinkTheLaunchArgumentsAndTheWebQueryGiveTheSameOptions', () => {
    const pairs = { 'data-dir': '/tmp/r', account: '1211:pw@h:5071', transport: 'TLS', seed: '1', script: 'wait=1,quit', lang: 'en' };
    const fromWeb = parse('http://localhost:8081/?' + q(pairs).slice(1) + '#frag');
    const fromLink = parseNativeLaunch('wisesip-messenger://launch' + q(pairs), () => undefined, true);
    const fromArgs = parseNativeLaunch(null, (name) => (pairs as Record<string, string>)[name], true);
    for (const options of [fromLink, fromArgs]) {
      expect(options.dataDir).toBe('/tmp/r');
      expect(options.account?.password).toBe('pw');
      expect(options.transport).toBe('tls');
      expect(options.seed).toBe(true);
      expect(options.script).toEqual([{ kind: 'wait', seconds: 1 }, { kind: 'quit' }]);
      expect(options.lang).toBe('en');
      expect(options).toEqual(fromWeb);
    }
  });

  it('aNameInTheLinkWinsOverTheLaunchArgumentOfThatName', () => {
    const args: Record<string, string> = { lang: 'uk', 'shots-dir': '/tmp/s' };
    const options = parseNativeLaunch('wisesip-messenger://launch?lang=en', (name) => args[name], true);
    expect(options.lang).toBe('en');
    expect(options.shotsDir).toBe('/tmp/s');
  });

  it('aCaCertificateComesAsAPathOrAsBase64', () => {
    expect(parse(q({ 'ca-pem': 'LS0tLS1CRUdJTg==' })).caPem).toBe('LS0tLS1CRUdJTg==');
    expect(parse(q({ 'ca-file': '/tmp/ca.pem' })).caPem).toBeUndefined();
    expect(parse(q({ 'ca-file': '/tmp/ca.pem', 'ca-pem': 'QUJD' }))).toMatchObject({ caFile: '/tmp/ca.pem', caPem: 'QUJD' });
  });

  it('aBadArgumentThrowsFromTheLaunchArgumentsToo', () => {
    expect(() => parseNativeLaunch(null, (name) => (name === 'lang' ? 'fr' : undefined), true)).toThrow(LaunchOptionsError);
    expect(() => parseNativeLaunch(null, (name) => (name === 'data-dir' ? '' : undefined), true)).toThrow(LaunchOptionsError);
  });

  it('whenAutomationIsNotAllowedEveryOptionIsIgnored', () => {
    const query = q({ 'data-dir': '/tmp/r', account: '1211:pw@h:5071', seed: '1', script: 'quit', bogus: 'x' });
    expect(parseLaunchQuery(query, false)).toEqual(defaultLaunchOptions());
    expect(isEmpty(parseLaunchQuery(query, false))).toBe(true);
    const read: string[] = [];
    const options = parseNativeLaunch('wisesip-messenger://launch' + query, (name) => (read.push(name), 'x'), false);
    expect(isEmpty(options)).toBe(true);
    expect(read).toEqual([]);
    expect(secureStoreService(options)).toBe('org.wisesip.messenger.expo');
  });
});
