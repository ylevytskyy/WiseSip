import type { ThemeMode } from '../design/theme';
import type { Language } from '../l10n/strings';

export interface Query {
  /** Absent when the address gives none: the saved choice (src/kit/settings.ts) decides. */
  theme: ThemeMode | undefined;
  lang: Language | undefined;
  /** capture=flat: draw what the in-app capture (NSView cacheDisplay) of the macOS demo draws: no glass or material surfaces. */
  flat: boolean;
}

/**
 * Reads ?theme=dark|light&lang=en|uk|pl&capture=flat; a key that is absent or unknown is left open, and the theme and language
 * the user chose in the menu apply. The launch keys (accounts, script, clock, preview, incoming) are read by src/model/web.ts.
 */
export function parseQuery(search: string): Query {
  const params = new URLSearchParams(search);
  const theme = params.get('theme');
  const lang = params.get('lang');
  return {
    theme: theme === 'light' || theme === 'dark' ? theme : undefined,
    lang: lang === 'en' || lang === 'uk' || lang === 'pl' ? lang : undefined,
    flat: params.get('capture') === 'flat',
  };
}
