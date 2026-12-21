import { defaultLaunchOptions, parseLaunchArgs, parseLaunchQuery, parseScriptStep, type ScriptStep } from '../launch';

const parse = parseLaunchArgs;

describe('LaunchOptions', () => {
  it('emptyIsDefaults', () => {
    expect(parse([])).toEqual(defaultLaunchOptions());
  });

  it('parsesEveryOption', () => {
    const o = parse([
      '--user', '1001', '--password', 'pw', '--server', '10.0.0.1', '--port', '5070',
      '--transport', 'tcp', '--synthetic', '--silent', '--auto-register', '--auto-answer',
      '--auto-call', '1002', '--log', '/tmp/a.log', '--snapshot', '/tmp/a.png',
      '--window-x', '40', '--window-y', '80.5',
    ]);
    expect(o.user).toBe('1001');
    expect(o.password).toBe('pw');
    expect(o.server).toBe('10.0.0.1');
    expect(o.port).toBe(5070);
    expect(o.tcp).toBe(true);
    expect(o.synthetic && o.silent && o.autoRegister && o.autoAnswer).toBe(true);
    expect(o.autoCall).toBe('1002');
    expect(o.logFile).toBe('/tmp/a.log');
    expect(o.snapshotFile).toBe('/tmp/a.png');
    expect(o.windowX).toBe(40);
    expect(o.windowY).toBe(80.5);
  });

  it('readsTheMicrophoneToneAndIgnoresOneThatIsNotAPositiveWholeNumber', () => {
    expect(parse(['--tone-hz', '1000']).microphoneToneHz).toBe(1000);
    expect(parse(['--tone-hz', '24000']).microphoneToneHz).toBe(24000);
    for (const bad of ['0', '-5', 'abc', '440.5', '24001']) expect(parse(['--tone-hz', bad]).microphoneToneHz).toBeUndefined();
    expect(parse(['--tone-hz']).microphoneToneHz).toBeUndefined();
    expect(parse(['--tone-hz', '1000']).isEphemeral).toBe(false);
  });

  it('transportIsCaseInsensitiveAndUdpIsFalse', () => {
    expect(parse(['--transport', 'UDP']).tcp).toBe(false);
    expect(parse(['--transport', 'TCP']).tcp).toBe(true);
    expect(parse(['--transport', 'sctp']).tcp).toBeUndefined();
  });

  it('badAndUnknownArgumentsAreIgnored', () => {
    const o = parse(['-NSDocumentRevisionsDebugMode', 'YES', '--port', 'abc', '--window-x', 'x', '--user']);
    expect(o).toEqual(defaultLaunchOptions());
    expect(parse(['--port', '70000']).port).toBeUndefined();
  });

  it('aScriptIsStepsInOrder', () => {
    const o = parse(['--script', 'wait=2.5,call=1003,call-audio=sip:a@b,answer,answer-audio,decline,hold,resume,mute,unmute,camera-off,camera-on,digits=12#,hang-up']);
    const expected: ScriptStep[] = [
      { kind: 'wait', seconds: 2.5 }, { kind: 'call', target: '1003', video: true },
      { kind: 'call', target: 'sip:a@b', video: false }, { kind: 'answer', video: true },
      { kind: 'answer', video: false }, { kind: 'decline' }, { kind: 'hold' }, { kind: 'resume' },
      { kind: 'mute', on: true }, { kind: 'mute', on: false }, { kind: 'camera', on: false },
      { kind: 'camera', on: true }, { kind: 'digits', digits: '12#' }, { kind: 'hangUp' },
    ];
    expect(o.script).toEqual(expected);
  });

  it('stepsThatAreNotUnderstoodAreLeftOut', () => {
    expect(parse(['--script', 'dance,wait=x,wait=-1,wait=inf,wait=nan,wait=1e999,call=,hold']).script).toEqual([{ kind: 'hold' }]);
    expect(parse(['--script']).script).toEqual([]);
  });

  it('cliAccountsAndEphemeral', () => {
    const o = parse(['--user', '1001', '--password', 'x']);
    expect(o.cliAccounts).toEqual([{ user: '1001', password: 'x' }]);
    expect(o.isEphemeral).toBe(true);
    expect(parse([]).isEphemeral).toBe(false);
    expect(parse([]).cliAccounts).toEqual([]);
    for (const flags of [['--password', 'x'], ['--server', 's'], ['--port', '5060'], ['--transport', 'tcp']]) {
      expect({ flags, e: parse(flags).isEphemeral }).toEqual({ flags, e: true });
    }
  });

  it('extraAccountsAreRepeatableAndSplitAtFirstColon', () => {
    const alone = parse(['--account', '1172:test1172']);
    expect(alone.isEphemeral).toBe(true);
    expect(alone.extraAccounts).toEqual([{ user: '1172', password: 'test1172' }]);
    const both = parse(['--account', '1172:a:b', '--user', '1001', '--password', 'x', '--account', '1171:p', '--window-png', '/tmp/w.png']);
    expect(both.cliAccounts).toEqual([
      { user: '1001', password: 'x' },
      { user: '1172', password: 'a:b' },
      { user: '1171', password: 'p' },
    ]);
    expect(both.windowPNG).toBe('/tmp/w.png');
    for (const bad of ['1172', ':pw', '1172:', ':']) {
      const o = parse(['--account', bad]);
      expect({ bad, ok: o.extraAccounts.length === 0 && !o.isEphemeral }).toEqual({ bad, ok: true });
    }
  });

  it('accountScriptSteps', () => {
    const o = parse(['--script', 'call-from=1171:1173,call-audio-from=1172:1174,answer=1171,hold=1171,resume=1171,hang-up=1172,merge,split=1171,wait-calls=2,screenshot,answer']);
    const expected: ScriptStep[] = [
      { kind: 'callFrom', user: '1171', target: '1173', video: true },
      { kind: 'callFrom', user: '1172', target: '1174', video: false },
      { kind: 'answerAccount', user: '1171' }, { kind: 'holdAccount', user: '1171' },
      { kind: 'resumeAccount', user: '1171' }, { kind: 'hangUpAccount', user: '1172' },
      { kind: 'merge' }, { kind: 'split', user: '1171' }, { kind: 'waitCalls', count: 2 },
      { kind: 'screenshot' }, { kind: 'answer', video: true },
    ];
    expect(o.script).toEqual(expected);
  });

  it('malformedAccountStepsAreLeftOut', () => {
    const bad = 'call-from=1171,call-from=:1173,call-from=1171:,split,wait-calls=0,wait-calls=9,wait-calls=x,wait-calls,merge=1,screenshot=1';
    expect(parse(['--script', bad]).script).toEqual([]);
    expect(parse(['--script', 'wait-calls=1,wait-calls=8']).script).toEqual([
      { kind: 'waitCalls', count: 1 }, { kind: 'waitCalls', count: 8 },
    ]);
  });
});

describe('launch from a URL query (web)', () => {
  it('script and accounts in the address give the same steps and accounts as the arguments', () => {
    const o = parseLaunchQuery('?accounts=1001,1002:pw:x&script=call=1003,wait=4,digits=12%23');
    expect(o.script).toEqual([
      { kind: 'call', target: '1003', video: true },
      { kind: 'wait', seconds: 4 },
      { kind: 'digits', digits: '12#' },
    ]);
    expect(o.extraAccounts).toEqual([
      { user: '1001', password: '' },
      { user: '1002', password: 'pw:x' },
    ]);
    expect(o.cliAccounts.map((a) => a.user)).toEqual(['1001', '1002']);
  });

  it('a percent-encoded comma or colon in a password stays in its account', () => {
    const o = parseLaunchQuery('?accounts=1001:p%252Cw%253A1,1002:plain');
    expect(o.extraAccounts).toEqual([
      { user: '1001', password: 'p,w:1' },
      { user: '1002', password: 'plain' },
    ]);
  });

  it('a query with neither is the defaults, and unknown keys and bad steps are ignored', () => {
    expect(parseLaunchQuery('')).toEqual(defaultLaunchOptions());
    expect(parseLaunchQuery('?state=one-account&lang=uk')).toEqual(defaultLaunchOptions());
    expect(parseLaunchQuery('?script=dance,hold').script).toEqual([{ kind: 'hold' }]);
  });

  it('a full URL and a fragment are accepted; a malformed escape does not throw', () => {
    expect(parseLaunchQuery('http://localhost:8081/?script=hold#top').script).toEqual([{ kind: 'hold' }]);
    expect(() => parseLaunchQuery('?script=%E0%A4%A')).not.toThrow();
  });

  it('shares the step grammar', () => {
    expect(parseScriptStep('merge')).toEqual({ kind: 'merge' });
    expect(parseScriptStep('merge=1')).toBeNull();
  });
});
