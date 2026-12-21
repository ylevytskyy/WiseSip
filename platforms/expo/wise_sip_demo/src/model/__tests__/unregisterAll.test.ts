import { startWebApp } from '../web';
import { toViewState } from '../viewState';

describe('Unregister in the account menu (Swift PhoneModel.unregister)', () => {
  it('takes every account offline', async () => {
    const app = await startWebApp('?accounts=1001:test1001,1002:test1002&clock=2026-01-01T07:05:13&script=wait=3');
    await app.scriptDone;
    expect(toViewState(app.model).accounts).toHaveLength(2);
    let told = 0;
    app.model.subscribe(() => { told += 1; });
    app.model.actions.unregister();
    expect(told).toBeGreaterThan(0);
    expect(toViewState(app.model).accounts).toEqual([]);
    expect(toViewState(app.model).isRegistered).toBe(false);
  });
});
