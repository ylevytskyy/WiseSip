// The app's strings in English and Ukrainian (generated from the Swift Messenger's tables by scripts/strings-to-ts.mjs).
import en from './en';
import uk from './uk';

export type L10nKey = keyof typeof en;
export type Language = 'en' | 'uk';

const tables: Record<Language, Record<L10nKey, string>> = { en, uk };
let current: Language = 'en';

export function setLanguage(language: Language): void {
  current = language;
}

export function getLanguage(): Language {
  return current;
}

/** `pattern` with %@, %d and %lld filled from the arguments in order; a placeholder past the arguments stays. */
export function format(pattern: string, ...args: (string | number)[]): string {
  let next = 0;
  return pattern.replace(/%(@|d|lld)/g, (whole) => (next < args.length ? String(args[next++]) : whole));
}

/** The string of `key` in the current language, formatted with the arguments. */
export function t(key: L10nKey, ...args: (string | number)[]): string {
  return format(tables[current][key] ?? en[key], ...args);
}
