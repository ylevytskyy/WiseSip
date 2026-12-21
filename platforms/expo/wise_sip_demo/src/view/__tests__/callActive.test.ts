import { startWebApp } from '../../model/web';
import { toViewState } from '../../model/viewState';
import { isCallActive, isCallIdle } from '../state';

const view = async (search: string) => {
  const app = await startWebApp(search);
  await app.scriptDone;
  return toViewState(app.model).call;
};
const CLOCK = '&clock=2026-01-01T07:05:13';

describe('what the stage reads of the call board (Swift isCallActive and isCallIdle)', () => {
  it('is idle with no row, and not active', async () => {
    const call = await view('?accounts=1001:test1001' + CLOCK + '&script=wait=3');
    expect([isCallIdle(call), isCallActive(call)]).toEqual([true, false]);
  });

  it('is active when the focus row is, also while the stage status of the dialer account is idle (the preview calls)', async () => {
    const call = await view('?accounts=1001:test1001&preview=2' + CLOCK + '&script=wait=3');
    expect(call.status).toEqual({ kind: 'idle' });
    expect([isCallIdle(call), isCallActive(call)]).toEqual([false, true]);
  });

  it('is not active while the call only dials', async () => {
    const call = await view('?accounts=1001:test1001' + CLOCK + '&script=wait=3,call=1003,wait=1');
    expect([isCallIdle(call), isCallActive(call)]).toEqual([false, false]);
  });
});
