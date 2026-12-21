import { Platform } from 'react-native';
import { MemoryStorage, webStorage, type KeyValueStorage } from './accountStore';
import type { ThemeMode } from '../design/theme';
import type { Language } from '../l10n/strings';

/** Swift ThemeMode: System follows the operating system. */
export type ThemeChoice = 'system' | ThemeMode;
/** Swift AppLanguage: System picks the first preferred language the app has. */
export type LanguageChoice = 'system' | Language;

export const themeModes: ThemeChoice[] = ['system', 'light', 'dark'];

/** Swift AppLanguage.allCases with its endonyms; System has none (its title is the localised "System"). */
export const appLanguages: { id: LanguageChoice; title: string | undefined }[] = [
  { id: 'system', title: undefined },
  { id: 'en', title: 'English' },
  { id: 'uk', title: 'Українська' },
  { id: 'pl', title: 'Polski' },
];

/** The keys Swift writes to UserDefaults. Appearance and language only: no secret is ever kept here. */
const Keys = { theme: 'themeMode', language: 'appLanguage' } as const;

const isTheme = (v: string | null): v is ThemeChoice => v !== null && (themeModes as string[]).includes(v);
const isLanguage = (v: string | null): v is LanguageChoice => v !== null && appLanguages.some((l) => l.id === v);

/** The theme and the language the user chose in the "..." menu, kept in `storage` (Swift @AppStorage and Localizer). */
export class AppSettings {
  private listeners = new Set<() => void>();

  private constructor(
    private readonly storage: KeyValueStorage,
    private _theme: ThemeChoice,
    private _language: LanguageChoice,
  ) {}

  static async open(storage: KeyValueStorage): Promise<AppSettings> {
    const [theme, language] = await Promise.all([storage.getItem(Keys.theme).catch(() => null), storage.getItem(Keys.language).catch(() => null)]);
    return new AppSettings(storage, isTheme(theme) ? theme : 'system', isLanguage(language) ? language : 'system');
  }

  get theme(): ThemeChoice {
    return this._theme;
  }

  get language(): LanguageChoice {
    return this._language;
  }

  async setTheme(theme: ThemeChoice): Promise<void> {
    if (theme === this._theme) return;
    this._theme = theme;
    this.notify();
    await this.storage.setItem(Keys.theme, theme).catch(() => undefined);
  }

  async setLanguage(language: LanguageChoice): Promise<void> {
    if (language === this._language) return;
    this._language = language;
    this.notify();
    await this.storage.setItem(Keys.language, language).catch(() => undefined);
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }

  private notify(): void {
    for (const l of [...this.listeners]) l();
  }
}

/** Swift ThemeEnvironmentView: an explicit mode wins, System takes the operating system's scheme (dark when it does not say). */
export function resolveTheme(choice: ThemeChoice, system: 'light' | 'dark' | null | undefined): ThemeMode {
  return choice === 'system' ? (system === 'light' ? 'light' : 'dark') : choice;
}

/** Swift Localizer.resolvedCode: Bundle.preferredLocalizations over the supported codes, English when none matches. */
export function resolveLanguage(choice: LanguageChoice, preferred: readonly string[]): Language {
  if (choice !== 'system') return choice;
  for (const tag of preferred) {
    const primary = tag.toLowerCase().split(/[-_]/)[0];
    if (primary === 'en' || primary === 'uk' || primary === 'pl') return primary;
  }
  return 'en';
}

/** The languages the system prefers, first the most wanted. */
export function systemLanguages(): string[] {
  if (typeof navigator !== 'undefined' && navigator.languages?.length) return [...navigator.languages];
  if (typeof navigator !== 'undefined' && navigator.language) return [navigator.language];
  try {
    return [Intl.DateTimeFormat().resolvedOptions().locale];
  } catch {
    return [];
  }
}

// eslint-disable-next-line @typescript-eslint/no-require-imports -- loaded only when the storage is made
const loadAsyncStorage = (): KeyValueStorage => require('@react-native-async-storage/async-storage').default as KeyValueStorage;

const browserStorage = (): Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> | undefined => {
  try {
    return typeof window !== 'undefined' ? window.localStorage : undefined;
  } catch {
    return undefined; // access to localStorage can throw when storage is blocked
  }
};

/**
 * Where the choices live: AsyncStorage on iOS and Android, localStorage on the web (memory when the browser blocks it).
 * `loadNative` is called only on a native platform.
 */
export function createSettingsStorage(
  os: string = Platform.OS,
  loadNative: () => KeyValueStorage = loadAsyncStorage,
  local?: Pick<Storage, 'getItem' | 'setItem' | 'removeItem'> | null,
): KeyValueStorage {
  if (os === 'ios' || os === 'android') return loadNative();
  const kept = local === undefined ? browserStorage() : local;
  return kept ? webStorage(kept) : new MemoryStorage();
}
