import type { LiveApp } from '../phone/native';

/**
 * Starts the app and hands it to `onStarted`. The returned function is the screen going away (an unmount, a reload): it shuts the app's
 * model down, which stops the phone, so no account stays registered and the microphone is released. An app that starts after that is
 * shut down at once and never handed over.
 */
export function launchApp(start: () => Promise<LiveApp>, onStarted: (app: LiveApp) => void): () => void {
  let alive = true;
  let started: LiveApp | null = null;
  void start().then((app) => {
    started = app;
    if (alive) onStarted(app);
    else void app.model.shutdown();
  });
  return () => {
    alive = false;
    if (started) void started.model.shutdown();
  };
}
