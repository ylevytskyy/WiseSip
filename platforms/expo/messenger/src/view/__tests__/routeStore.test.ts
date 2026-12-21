// The views' hold on the ScreenRoute (src/view/routeStore.ts): a change made through it redraws its readers.
import { ScreenRoute } from '../../kit/screenRoute';
import { RouteStore } from '../routeStore';

describe('RouteStore', () => {
  it('an update changes the route and tells every subscriber once', () => {
    const store = new RouteStore();
    const heard: number[] = [];
    store.subscribe(() => heard.push(1));
    store.subscribe(() => heard.push(2));
    store.update((route) => {
      route.chat = { user: '1221', peer: '1212' };
    });
    expect(store.route.chat).toEqual({ user: '1221', peer: '1212' });
    expect(heard).toEqual([1, 2]);
  });

  it('each update gives a new version, so a reader redraws', () => {
    const store = new RouteStore();
    const before = store.version();
    store.update((route) => {
      route.showsContact = true;
    });
    expect(store.version()).not.toBe(before);
  });

  it('an unsubscribed reader is not told', () => {
    const store = new RouteStore();
    let told = 0;
    const unsubscribe = store.subscribe(() => (told += 1));
    unsubscribe();
    store.update((route) => {
      route.section = 'calls';
    });
    expect(told).toBe(0);
  });

  it('a script step the runner applies on the route itself is seen by the readers', () => {
    const store = new RouteStore();
    let told = 0;
    store.subscribe(() => (told += 1));
    const route: ScreenRoute = store.route; // what the automation runner is handed
    expect(route.apply({ kind: 'open', peer: '1212' }, '1221')).toBe(true);
    expect(store.route.chat).toEqual({ user: '1221', peer: '1212' });
    expect(told).toBe(1);
  });

  it('a step that does not apply tells nobody', () => {
    const store = new RouteStore();
    let told = 0;
    store.subscribe(() => (told += 1));
    expect(store.route.apply({ kind: 'screen', screen: 'contact' }, '1221')).toBe(false);
    expect(told).toBe(0);
  });
});
