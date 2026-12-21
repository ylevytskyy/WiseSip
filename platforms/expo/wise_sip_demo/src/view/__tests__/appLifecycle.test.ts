import { launchApp } from '../appLifecycle';
import type { LiveApp } from '../../phone/native';

function fakeApp() {
  const shutdown = jest.fn(async () => undefined);
  return { app: { model: { shutdown }, scriptDone: Promise.resolve() } as unknown as LiveApp, shutdown };
}
const tick = async () => { for (let i = 0; i < 10; i++) await Promise.resolve(); };

describe('the app that a screen starts', () => {
  it('is handed to the screen once started, and shut down when the screen goes', async () => {
    const { app, shutdown } = fakeApp();
    const seen: LiveApp[] = [];
    const leave = launchApp(async () => app, (a) => seen.push(a));
    await tick();
    expect(seen).toEqual([app]);
    expect(shutdown).not.toHaveBeenCalled();
    leave();
    expect(shutdown).toHaveBeenCalledTimes(1);
  });

  it('is shut down at once, and never handed over, when the screen has gone before it started', async () => {
    const { app, shutdown } = fakeApp();
    let finish: (a: LiveApp) => void = () => undefined;
    const seen: LiveApp[] = [];
    const leave = launchApp(() => new Promise<LiveApp>((resolve) => { finish = resolve; }), (a) => seen.push(a));
    leave();
    finish(app);
    await tick();
    expect(seen).toEqual([]);
    expect(shutdown).toHaveBeenCalledTimes(1);
  });
});
