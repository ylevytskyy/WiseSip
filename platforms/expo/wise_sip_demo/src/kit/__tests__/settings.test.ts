import { AppSettings, appLanguages, createSettingsStorage, resolveLanguage, resolveTheme, themeModes } from '../settings';
import { MemoryStorage } from '../accountStore';

describe('AppSettings (Swift ThemeMode in @AppStorage("themeMode"), Localizer.language in "appLanguage")', () => {
  it('starts on System for both when nothing is saved', async () => {
    const settings = await AppSettings.open(new MemoryStorage());
    expect(settings.theme).toBe('system');
    expect(settings.language).toBe('system');
  });

  it('keeps the theme and the language across a reopen of the same storage', async () => {
    const storage = new MemoryStorage();
    const first = await AppSettings.open(storage);
    await first.setTheme('light');
    await first.setLanguage('uk');
    const again = await AppSettings.open(storage);
    expect(again.theme).toBe('light');
    expect(again.language).toBe('uk');
  });

  it('writes the two Swift keys with their raw values and nothing else', async () => {
    const storage = new MemoryStorage();
    const settings = await AppSettings.open(storage);
    await settings.setTheme('dark');
    await settings.setLanguage('pl');
    expect([...storage.entries()].sort()).toEqual([['appLanguage', 'pl'], ['themeMode', 'dark']]);
  });

  it('takes a saved value it does not know for System', async () => {
    const storage = new MemoryStorage();
    await storage.setItem('themeMode', 'sepia');
    await storage.setItem('appLanguage', 'de');
    const settings = await AppSettings.open(storage);
    expect([settings.theme, settings.language]).toEqual(['system', 'system']);
  });

  it('tells its listeners when a choice changes, and not when it is chosen again', async () => {
    const settings = await AppSettings.open(new MemoryStorage());
    const seen: string[] = [];
    const stop = settings.subscribe(() => seen.push(settings.theme + '/' + settings.language));
    await settings.setTheme('light');
    await settings.setTheme('light');
    await settings.setLanguage('pl');
    stop();
    await settings.setTheme('dark');
    expect(seen).toEqual(['light/system', 'light/pl']);
  });

  it('lists the choices as Swift does: System, Light, Dark and System, English, Українська, Polski', () => {
    expect(themeModes).toEqual(['system', 'light', 'dark']);
    expect(appLanguages).toEqual([
      { id: 'system', title: undefined },
      { id: 'en', title: 'English' },
      { id: 'uk', title: 'Українська' },
      { id: 'pl', title: 'Polski' },
    ]);
  });
});

describe('what System means', () => {
  it('follows the operating system scheme for the theme, and dark when it does not say', () => {
    expect(resolveTheme('system', 'light')).toBe('light');
    expect(resolveTheme('system', 'dark')).toBe('dark');
    expect(resolveTheme('system', null)).toBe('dark');
    expect(resolveTheme('light', 'dark')).toBe('light');
  });

  it('picks the first preferred language the app has, else English', () => {
    expect(resolveLanguage('system', ['de-DE', 'uk-UA', 'pl'])).toBe('uk');
    expect(resolveLanguage('system', ['PL_pl'])).toBe('pl');
    expect(resolveLanguage('system', ['fr'])).toBe('en');
    expect(resolveLanguage('system', [])).toBe('en');
    expect(resolveLanguage('pl', ['uk'])).toBe('pl');
  });
});

describe('where the choices are kept', () => {
  it('uses localStorage on the web and never loads AsyncStorage there', async () => {
    const ls = new Map<string, string>();
    const local = { getItem: (k: string) => ls.get(k) ?? null, setItem: (k: string, v: string) => void ls.set(k, v), removeItem: (k: string) => void ls.delete(k) };
    const load = jest.fn();
    const storage = createSettingsStorage('web', load, local);
    await storage.setItem('themeMode', 'light');
    expect(ls.get('themeMode')).toBe('light');
    expect(load).not.toHaveBeenCalled();
  });

  it.each(['ios', 'android'])('uses AsyncStorage on %s', async (os) => {
    const kept = new Map<string, string>();
    const native = {
      getItem: async (k: string) => kept.get(k) ?? null,
      setItem: async (k: string, v: string) => void kept.set(k, v),
      removeItem: async (k: string) => void kept.delete(k),
    };
    const storage = createSettingsStorage(os, () => native);
    await storage.setItem('appLanguage', 'uk');
    expect(kept.get('appLanguage')).toBe('uk');
  });

  it('falls back to memory when the web has no localStorage (a blocked or private window)', async () => {
    const storage = createSettingsStorage('web', jest.fn(), null);
    await storage.setItem('themeMode', 'dark');
    expect(await storage.getItem('themeMode')).toBe('dark');
  });
});
