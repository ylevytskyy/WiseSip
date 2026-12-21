/** One step of `--script` (or `script=` in the address): what a person would do, done by the app itself at its time. */
export type ScriptStep =
  /** Seconds to let pass before the next step. */
  | { kind: 'wait'; seconds: number }
  | { kind: 'call'; target: string; video: boolean }
  | { kind: 'answer'; video: boolean }
  | { kind: 'decline' }
  | { kind: 'hold' }
  | { kind: 'resume' }
  | { kind: 'mute'; on: boolean }
  | { kind: 'camera'; on: boolean }
  | { kind: 'digits'; digits: string }
  | { kind: 'hangUp' }
  /** `call-from=1171:1173`, `call-audio-from=1171:1173`: the account `user` dials `target`. */
  | { kind: 'callFrom'; user: string; target: string; video: boolean }
  /** `answer=<user>`: the account `user` answers its ringing call. */
  | { kind: 'answerAccount'; user: string }
  | { kind: 'holdAccount'; user: string }
  | { kind: 'resumeAccount'; user: string }
  | { kind: 'hangUpAccount'; user: string }
  | { kind: 'merge' }
  | { kind: 'split'; user: string }
  /** Waits up to 30 s until this many accounts have a call (1...8). */
  | { kind: 'waitCalls'; count: number }
  | { kind: 'screenshot' };

const DECIMAL = /^[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?$/;
const INTEGER = /^[+-]?\d+$/;

/** Swift `Double(text)`, decimal forms only; nil when it is not a finite number. */
function toDouble(text: string): number | null {
  if (!DECIMAL.test(text)) return null;
  const n = Number(text);
  return Number.isFinite(n) ? n : null;
}

/** Swift `UInt16(text)`. */
function toUInt16(text: string): number | null {
  if (!INTEGER.test(text)) return null;
  const n = Number(text);
  return n >= 0 && n <= 65535 ? n : null;
}

/** Swift `split(separator:, maxSplits: 1)`, which leaves out empty pieces. */
function splitOnceOmittingEmpty(text: string, separator: string): string[] {
  const at = text.indexOf(separator);
  const pieces = at < 0 ? [text] : [text.slice(0, at), text.slice(at + separator.length)];
  return pieces.filter((p) => p.length > 0);
}

/** Swift `split(separator:, maxSplits: 1, omittingEmptySubsequences: false)`. */
function splitOnce(text: string, separator: string): string[] {
  const at = text.indexOf(separator);
  return at < 0 ? [text] : [text.slice(0, at), text.slice(at + separator.length)];
}

/**
 * `wait=2`, `call=1003`, `call-audio=1003`, `answer`, `answer-audio`, `decline`, `hold`, `resume`, `mute`, `unmute`,
 * `camera-off`, `camera-on`, `digits=12#`, `hang-up`; per account: `call-from=1171:1173`, `call-audio-from=`,
 * `answer=<user>`, `hold=<user>`, `resume=<user>`, `hang-up=<user>`, `split=<user>`; `merge`, `wait-calls=2`,
 * `screenshot`; null for anything else.
 */
export function parseScriptStep(text: string): ScriptStep | null {
  const parts = splitOnceOmittingEmpty(text, '=');
  const name = parts[0] ?? '';
  const value = parts.length === 2 && parts[1].length > 0 ? parts[1] : null;
  if (value !== null) {
    switch (name) {
      case 'wait': {
        const seconds = toDouble(value);
        return seconds !== null && seconds >= 0 && seconds <= 3600 ? { kind: 'wait', seconds } : null;
      }
      case 'call-from':
      case 'call-audio-from': {
        const pair = splitOnce(value, ':');
        if (pair.length !== 2 || !pair[0] || !pair[1]) return null;
        return { kind: 'callFrom', user: pair[0], target: pair[1], video: name === 'call-from' };
      }
      case 'answer': return { kind: 'answerAccount', user: value };
      case 'hold': return { kind: 'holdAccount', user: value };
      case 'resume': return { kind: 'resumeAccount', user: value };
      case 'hang-up': return { kind: 'hangUpAccount', user: value };
      case 'split': return { kind: 'split', user: value };
      case 'wait-calls': {
        if (!INTEGER.test(value)) return null;
        const n = Number(value);
        return n >= 1 && n <= 8 ? { kind: 'waitCalls', count: n } : null;
      }
      case 'call': return { kind: 'call', target: value, video: true };
      case 'call-audio': return { kind: 'call', target: value, video: false };
      case 'digits': return { kind: 'digits', digits: value };
      default: return null;
    }
  }
  switch (name) {
    case 'merge': return { kind: 'merge' };
    case 'screenshot': return { kind: 'screenshot' };
    case 'answer': return { kind: 'answer', video: true };
    case 'answer-audio': return { kind: 'answer', video: false };
    case 'decline': return { kind: 'decline' };
    case 'hold': return { kind: 'hold' };
    case 'resume': return { kind: 'resume' };
    case 'mute': return { kind: 'mute', on: true };
    case 'unmute': return { kind: 'mute', on: false };
    case 'camera-off': return { kind: 'camera', on: false };
    case 'camera-on': return { kind: 'camera', on: true };
    case 'hang-up': return { kind: 'hangUp' };
    default: return null;
  }
}

export function parseScript(text: string): ScriptStep[] {
  const steps: ScriptStep[] = [];
  for (const piece of text.split(',')) {
    if (!piece) continue;
    const step = parseScriptStep(piece);
    if (step) steps.push(step);
  }
  return steps;
}

/** An account given at launch. */
export interface LaunchAccount {
  user: string;
  password: string;
}

/** The launch arguments of the demo app. Unknown or malformed arguments are ignored. */
export interface LaunchOptions {
  user?: string;
  password?: string;
  server?: string;
  port?: number;
  /** undefined: not given; false: UDP; true: TCP. */
  tcp?: boolean;
  synthetic: boolean;
  /** `--tone-hz`: the microphone tone of the real audio path, in hertz; undefined: the module's own (440 synthetic, none otherwise). */
  microphoneToneHz?: number;
  silent: boolean;
  autoRegister: boolean;
  autoAnswer: boolean;
  autoCall?: string;
  /** Steps the app takes by itself after it started, comma-separated in `--script`. */
  script: ScriptStep[];
  logFile?: string;
  snapshotFile?: string;
  windowX?: number;
  windowY?: number;
  /** `--account user:password`, repeatable; server, port and transport come from the shared flags. */
  extraAccounts: LaunchAccount[];
  windowPNG?: string;
  /** Any of the five account flags, or an extra account: the accounts live in an ephemeral store. */
  readonly isEphemeral: boolean;
  /** `--user`/`--password` first (when a user is given), then the extra accounts. */
  readonly cliAccounts: LaunchAccount[];
}

/** Positive whole number of hertz (a microphone tone); anything else is undefined. */
export function toToneHz(text: string | undefined): number | undefined {
  if (text === undefined || !/^\d+$/.test(text)) return undefined;
  const n = Number(text);
  return n > 0 && n <= 24000 ? n : undefined;
}

export function defaultLaunchOptions(): LaunchOptions {
  return {
    synthetic: false,
    silent: false,
    autoRegister: false,
    autoAnswer: false,
    script: [],
    extraAccounts: [],
    get isEphemeral() {
      return (
        this.user !== undefined || this.password !== undefined || this.server !== undefined ||
        this.port !== undefined || this.tcp !== undefined || this.extraAccounts.length > 0
      );
    },
    get cliAccounts() {
      const all: LaunchAccount[] = [];
      if (this.user) all.push({ user: this.user, password: this.password ?? '' });
      return all.concat(this.extraAccounts);
    },
  };
}

/** `args` excludes the program name. */
export function parseLaunchArgs(args: readonly string[]): LaunchOptions {
  const o = defaultLaunchOptions();
  let i = 0;
  const value = (): string | undefined => {
    if (i + 1 >= args.length) return undefined;
    i += 1;
    return args[i];
  };
  const number = (v: string | undefined, f: (t: string) => number | null) => (v === undefined ? undefined : f(v) ?? undefined);
  while (i < args.length) {
    switch (args[i]) {
      case '--user': o.user = value(); break;
      case '--password': o.password = value(); break;
      case '--server': o.server = value(); break;
      case '--port': o.port = number(value(), toUInt16); break;
      case '--transport': {
        const t = value()?.toLowerCase();
        if (t === 'udp') o.tcp = false;
        else if (t === 'tcp') o.tcp = true;
        break;
      }
      case '--synthetic': o.synthetic = true; break;
      case '--tone-hz': o.microphoneToneHz = toToneHz(value()); break;
      case '--silent': o.silent = true; break;
      case '--auto-register': o.autoRegister = true; break;
      case '--auto-answer': o.autoAnswer = true; break;
      case '--auto-call': o.autoCall = value(); break;
      case '--script': o.script = parseScript(value() ?? ''); break;
      case '--account': {
        const v = value();
        if (v !== undefined) {
          const pair = splitOnce(v, ':');
          if (pair.length === 2 && pair[0] && pair[1]) o.extraAccounts.push({ user: pair[0], password: pair[1] });
        }
        break;
      }
      case '--window-png': o.windowPNG = value(); break;
      case '--log': o.logFile = value(); break;
      case '--snapshot': o.snapshotFile = value(); break;
      case '--window-x': o.windowX = number(value(), toDouble); break;
      case '--window-y': o.windowY = number(value(), toDouble); break;
      default: break;
    }
    i += 1;
  }
  return o;
}

function decode(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/**
 * The launch of the web build: `?script=call=1003,wait=4&accounts=1001,1002:pw`. `script` is the `--script` value;
 * `accounts` is a comma-separated list of `user` or `user:password` (a missing password is empty). Other keys
 * are ignored. Accepts a whole URL, a `?query` or the bare query; a fragment is dropped.
 */
export function parseLaunchQuery(url: string): LaunchOptions {
  const noFragment = url.split('#')[0];
  const at = noFragment.indexOf('?');
  const query = at >= 0 ? noFragment.slice(at + 1) : noFragment.startsWith('http') ? '' : noFragment;
  const params = new Map<string, string>();
  for (const pair of query.split('&')) {
    if (!pair) continue;
    const eq = pair.indexOf('=');
    const key = decode(eq < 0 ? pair : pair.slice(0, eq));
    if (!params.has(key)) params.set(key, decode(eq < 0 ? '' : pair.slice(eq + 1)));
  }
  const o = defaultLaunchOptions();
  o.script = parseScript(params.get('script') ?? '');
  // URL accounts are for the test PBX only: a password in an address is visible in history, logs and the Referer.
  // The query is decoded once for the key; user and password are percent-encoded again inside it, so a comma or a colon
  // in a password is written %2C or %3A (and a literal % as %25), e.g. `accounts=1001:p%252Cw` is password `p,w`.
  for (const item of (params.get('accounts') ?? '').split(',')) {
    const [rawUser, rawPassword = ''] = splitOnce(item, ':');
    const user = decode(rawUser);
    if (user) o.extraAccounts.push({ user, password: decode(rawPassword) });
  }
  return o;
}
