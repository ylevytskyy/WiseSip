import en from './en';
import pl from './pl';
import uk from './uk';

export type L10nKey = keyof typeof en;
export type Language = 'en' | 'uk' | 'pl';

const tables: Record<Language, Record<L10nKey, string>> = { en, uk, pl };
let current: Language = 'en';

export function setLanguage(language: Language): void {
  current = language;
}

export function getLanguage(): Language {
  return current;
}

/** The string of `key` in the current language; %@, %d and %lld take the arguments in order. */
export function t(key: L10nKey, ...args: (string | number)[]): string {
  const format = tables[current][key] ?? en[key];
  let next = 0;
  return format.replace(/%(@|d|lld)/g, (whole) => (next < args.length ? String(args[next++]) : whole));
}
