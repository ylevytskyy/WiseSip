// The views' hold on the `ScreenRoute` (src/kit/screenRoute.ts has no subscription): the views change it through
// `update`, the automation runner through the route's own `apply`; both tell the readers, so `useRoute` redraws them
// (Swift observes the route itself).
import { createContext, useContext, useSyncExternalStore } from 'react';

import type { ScriptStep } from '../kit/launchOptions';
import { ScreenRoute } from '../kit/screenRoute';

/** A route whose applied steps are told to its store (the runner is handed this route). */
class ObservedRoute extends ScreenRoute {
  constructor(private readonly applied: () => void) {
    super();
  }

  override apply(step: ScriptStep, user: string): boolean {
    const done = super.apply(step, user);
    if (done) this.applied();
    return done;
  }
}

export class RouteStore {
  private listeners = new Set<() => void>();
  private changes = 0;
  readonly route: ScreenRoute = new ObservedRoute(() => this.changed());

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  /** A number that changes with every update (what a reader compares). */
  version = (): number => this.changes;

  /** Changes the route and tells the readers. */
  update(change: (route: ScreenRoute) => void): void {
    change(this.route);
    this.changed();
  }

  private changed(): void {
    this.changes += 1;
    for (const listener of [...this.listeners]) listener();
  }
}

export const RouteContext = createContext<RouteStore | null>(null);

/** The route store of the app, and a redraw whenever the route changes. */
export function useRoute(): RouteStore {
  const store = useContext(RouteContext);
  if (!store) throw new Error('useRoute outside RouteContext');
  useSyncExternalStore(store.subscribe, store.version, store.version);
  return store;
}
