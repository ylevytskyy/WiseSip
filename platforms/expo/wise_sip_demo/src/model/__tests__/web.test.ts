import { startWebApp } from '../web';
import { toViewState } from '../viewState';

const CLOCK = 'clock=2026-01-01T07:05:13';
const view = (app: Awaited<ReturnType<typeof startWebApp>>) => toViewState(app.model);

describe('the web build launched by its address', () => {
  it('starts like the macOS demo without a saved account: nothing registered, no calls, a sign-in form to fill', async () => {
    const app = await startWebApp('');
    await app.scriptDone;
    const v = view(app);
    expect(v.accounts).toEqual([]);
    expect(v.isRegistered).toBe(false);
    expect(v.call.rows).toEqual([]);
    expect(v.signIn).toMatchObject({ user: '', server: '', portText: '5060', canRegister: false });
    expect(v.log.map((e) => e.text)).toEqual(['WiseSipDemo started']);
  });

  it('registers the accounts of the address at 127.0.0.1:5070 and runs its script on a frozen clock', async () => {
    const app = await startWebApp('?accounts=1001:test1001&' + CLOCK + '&script=wait=3,call-audio=1003,wait-calls=1,wait=4');
    await app.scriptDone;
    const v = view(app);
    expect(v.accounts.map((a) => [a.label, a.port, a.registration.kind])).toEqual([['1001@127.0.0.1', 5070, 'registered']]);
    expect(v.call.status).toEqual({ kind: 'active', video: false, held: false, remoteHeld: false });
    expect(v.call.rows.map((r) => [r.peer, r.elapsedSeconds])).toEqual([['1003', 4]]);
    expect(v.call.remoteLevel).toBe(0.25);
    expect(v.log.map((e) => [e.time, e.text]).slice(0, 4)).toEqual([
      ['07:05:13', 'WiseSipDemo started'],
      ['07:05:13', 'registering 1001@127.0.0.1:5070 over UDP'],
      ['07:05:13', '1001: registered, expires in 3599 s'],
      ['07:05:16', '1001: calling 1003'],
    ]);
  });

  it('shows the counters of a real Core after a 4 s video call, and none moving while it is held', async () => {
    const app = await startWebApp('?accounts=1001:test1001&' + CLOCK + '&script=wait=3,call=1003,wait-calls=1,wait=4');
    await app.scriptDone;
    // Reference/video-call.png reads 159 and 154 audio packets, 261 and 259 video packets, 48 and 47 pictures, 273 KB.
    expect(view(app).stats?.counters).toMatchObject({
      audioRtpSent: 160, audioRtpReceived: 155, videoRtpSent: 261, videoRtpReceived: 259, videoFramesEncoded: 48, videoFramesDecoded: 47, videoBytesSent: 261 * 1256,
    });
    const held = await startWebApp('?accounts=1001:test1001&' + CLOCK + '&script=wait=3,call=1003,wait-calls=1,wait=4,hold,wait=2');
    await held.scriptDone;
    const s = view(held).stats;
    expect(s?.counters?.audioRtpSent).toBe(160);
    expect(s?.rates.at(-1)).toMatchObject({ videoKbitOut: 0, fpsIn: 0, fpsOut: 0, audioPacketsIn: 0 });
  });

  it('does not move the frozen clock by itself', async () => {
    const app = await startWebApp('?accounts=1001:test1001&' + CLOCK);
    await app.scriptDone;
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(view(app).isRegistered).toBe(false);
  });

  it('lists a second account and registers both', async () => {
    const app = await startWebApp('?accounts=1001:test1001,1003:test1003&' + CLOCK + '&script=wait=4');
    await app.scriptDone;
    expect(view(app).accounts.map((a) => [a.label, a.registration.kind])).toEqual([['1001@127.0.0.1', 'registered'], ['1003@127.0.0.1', 'registered']]);
  });

  it('rings account 1001 with a video call from 1003 at the time of incoming=', async () => {
    const app = await startWebApp('?accounts=1001:test1001&incoming=1003:6&' + CLOCK + '&script=wait=8');
    await app.scriptDone;
    const v = view(app);
    expect(v.call.status).toEqual({ kind: 'incoming', from: 'sip:1003@172.20.0.2', video: true });
    expect(v.log.at(-1)).toMatchObject({ time: '07:05:19', text: '1001: incoming call from sip:1003@172.20.0.2 (video)' });
  });

  it('shows two preview calls of Alice Moreau and Bohdan Kovalenko, merged, answered 20 and 27 s before the script ends', async () => {
    const app = await startWebApp('?accounts=1001:test1001&preview=2&' + CLOCK + '&script=wait=3');
    await app.scriptDone;
    const v = view(app);
    expect(v.call.rows.map((r) => [r.accountLabel, r.peer, r.mode, r.video, r.elapsedSeconds])).toEqual([
      ['1171@127.0.0.1', 'Alice Moreau', 'merged', true, 23],
      ['1172@127.0.0.1', 'Bohdan Kovalenko', 'merged', true, 30],
    ]);
    expect(v.call.canMerge).toBe(false);
    // As in the Swift demo, whose preview calls have no phone behind them: the stage's status is the dialer account's, and no stats run.
    expect(v.call.status).toEqual({ kind: 'idle' });
    expect(v.stats).toBeUndefined();
    expect(v.accounts.map((a) => a.label)).toEqual(['1001@127.0.0.1']);
    expect(v.log.map((e) => e.text)).toEqual(['WiseSipDemo started', 'registering 1001@127.0.0.1:5070 over UDP', '1001: registered, expires in 3599 s']);
  });

  it('shows four preview calls with a merge to offer, one held and one audio call', async () => {
    const app = await startWebApp('?accounts=1001:test1001&preview=4&' + CLOCK + '&script=wait=3');
    await app.scriptDone;
    const v = view(app);
    expect(v.call.rows.map((r) => r.mode)).toEqual(['merged', 'merged', 'held', 'merged']);
    expect(v.call.canMerge).toBe(true);
    expect(v.call.tiles.map((t) => t.hasPicture)).toEqual([true, true, true, false]);
  });

  it('seeds saved profiles from the address (label:user:password:on|off) and registers the ones switched on', async () => {
    const app = await startWebApp(
      '?profiles=' + encodeURIComponent('Alice (1171):1171:test1171:on,Bob (1172):1172:test1172:on,Spare (1173):1173:test1173:off') + '&' + CLOCK + '&script=wait=4',
    );
    await app.scriptDone;
    const v = view(app);
    expect(v.accounts.map((a) => [a.label, a.registration.kind])).toEqual([['Alice (1171)', 'registered'], ['Bob (1172)', 'registered']]);
    expect(app.model.accountStore.profiles.map((p) => [p.label, p.user, p.domain, p.port, p.register])).toEqual([
      ['Alice (1171)', '1171', '127.0.0.1', 5070, true],
      ['Bob (1172)', '1172', '127.0.0.1', 5070, true],
      ['Spare (1173)', '1173', '127.0.0.1', 5070, false],
    ]);
    expect(await app.model.loadPassword(app.model.accountStore.profiles[0].id)).toBe('test1171');
    expect(v.accountEditor).toBeUndefined();
  });

  it('opens the account editor with editor=1', async () => {
    const app = await startWebApp('?profiles=' + encodeURIComponent('Alice:1171:pw:on') + '&editor=1&' + CLOCK + '&script=wait=4');
    await app.scriptDone;
    expect(view(app).accountEditor?.profiles.map((p) => [p.label, p.on, p.registration.kind])).toEqual([['Alice', true, 'registered']]);
  });
});
