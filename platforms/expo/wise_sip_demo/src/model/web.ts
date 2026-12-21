import { AccountStore, MemoryStorage } from '../kit/accountStore';
import { makeDraft } from '../kit/accountProfile';
import { parseLaunchQuery, type LaunchOptions } from '../kit/launch';
import { InMemorySecretStore } from '../kit/secrets';
import { ManualClock, SimulatedPhone, systemClock, type Clock } from '../phone/simulated';
import { runScript, virtualSleep, type Sleep } from './launch';
import { PhoneModel } from './phoneModel';

/** The address of the test PBX the macOS references were captured against: its Asterisk is at 127.0.0.1:5070. */
const PBX = { server: '127.0.0.1', port: 5070 };
/** What a far end that calls us writes as its address (the Docker network of that PBX). */
const FAR_END_HOST = '172.20.0.2';

/** What the address asks for; keys are those of parseLaunchQuery (`accounts`, `script`) and these. */
export interface WebLaunch {
  launch: LaunchOptions;
  /** `clock=<ISO time>`: the app runs on a frozen clock that starts there and moves only as the script waits. */
  clockStart?: number;
  /** `preview=2|4` (WISESIP_DEMO_PREVIEW_TILES): that many calls nobody made. */
  preview?: number;
  /** `profiles=Alice:1171:secret:on,Spare:1173:secret:off` (label:user:password:on|off): saved profiles of the test PBX, in memory. */
  profiles?: { label: string; user: string; password: string; on: boolean }[];
  /** `editor=1`: the account editor is open from the start. */
  editor?: boolean;
  /** `incoming=1003:6`: the far end 1003 calls the first account 6 s after the launch, with video. */
  incoming?: { user: string; seconds: number };
}

export function parseWebLaunch(search: string): WebLaunch {
  const launch = parseLaunchQuery(search);
  // Accounts in the address are of the test PBX, and the references were captured with the test pattern and tone, auto-registered.
  if (launch.extraAccounts.length > 0) Object.assign(launch, PBX, { synthetic: true, silent: true, autoRegister: true });
  const params = new URLSearchParams(search);
  const out: WebLaunch = { launch };
  const clock = params.get('clock');
  if (clock !== null && !Number.isNaN(Date.parse(clock))) out.clockStart = Date.parse(clock);
  const preview = Number(params.get('preview'));
  if (Number.isInteger(preview) && preview >= 2 && preview <= 4) out.preview = preview;
  const profiles = (params.get('profiles') ?? '').split(',').flatMap((item) => {
    const [label, user, password = '', state = 'off'] = item.split(':');
    return user ? [{ label, user, password, on: state === 'on' }] : [];
  });
  if (profiles.length > 0) {
    out.profiles = profiles;
    // Saved profiles of the references' PBX, registered with the test pattern and tone; only the ones switched on register.
    // Not PBX: a server or port on the launch would make the session ephemeral, and its store the CLI's.
    Object.assign(launch, { synthetic: true, silent: true });
  }
  if (params.get('editor') === '1') out.editor = true;
  const [user, seconds] = (params.get('incoming') ?? '').split(':');
  if (user && Number.isFinite(Number(seconds)) && seconds !== '') out.incoming = { user, seconds: Number(seconds) };
  return out;
}

export interface WebApp {
  model: PhoneModel;
  phone: SimulatedPhone;
  clock: Clock;
  /** Resolves when the launch script has run to its end (at once without one). */
  scriptDone: Promise<void>;
}

const realSleep: Sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * The web build's phone: the real PhoneModel over a SimulatedPhone whose far end answers every call after 2 s (1003 answers
 * as the references' helper did), launched by the address. Without `clock` time is the system's.
 */
export async function startWebApp(search: string): Promise<WebApp> {
  const { launch, clockStart, preview, incoming, profiles, editor } = parseWebLaunch(search || '');
  const manual = clockStart !== undefined ? new ManualClock(clockStart) : null;
  const clock: Clock = manual ?? systemClock;
  // What a real Core's counters looked like in the references (reference/video-call.png and hold.png): media 0.8 s after the answer,
  // 15 pictures and about 82 packets a second, a little behind on the receiving side, and none while held.
  const phone = new SimulatedPhone({
    clock,
    media: {
      startDelayMs: 800, audioLagMs: 100, videoLagMs: 20, videoPacketsPerFrame: 5.44, videoBytesPerPacket: 1256, keyframesSent: 2, pliSent: 1,
      pauseOnHold: true,
    },
  });
  // The far end of the references was a synthetic tone: the audio call's avatar pulses at this level (reference/audio-call.png).
  // The saved profiles live in memory only: on the web a password never reaches localStorage.
  let store: AccountStore | undefined;
  if (profiles) {
    store = await AccountStore.open({ storage: new MemoryStorage(), secrets: new InMemorySecretStore() });
    for (const p of profiles) {
      await store.save(makeDraft({ label: p.label, user: p.user, password: p.password, domain: PBX.server, portText: String(PBX.port), register: p.on }));
    }
  }
  const model = await PhoneModel.create({ phone, clock, launch, store, farEndLevel: 0.25 });
  if (editor) model.showAccountEditor = true;
  const sleep = manual ? virtualSleep(manual) : realSleep;
  if (incoming) {
    clock.setTimeout(() => {
      const key = model.dialSession?.key;
      if (key) phone.injectIncoming(key, 'sip:' + incoming.user + '@' + FAR_END_HOST, true);
    }, incoming.seconds * 1000);
  }
  const scriptDone = (async () => {
    await sleep(0);
    if (preview !== undefined) await model.installPreview(preview, (count) => phone.installPreviewCalls(count));
    await runScript(model, launch.script, sleep);
  })();
  return { model, phone, clock, scriptDone };
}
