import { createContext, useContext } from 'react';
import type { LanguageChoice, ThemeChoice } from '../kit/settings';

/** The user's appearance and language choice and how the "..." menu changes it (provided by App, kept by src/kit/settings.ts). */
export interface SettingsValue {
  theme: ThemeChoice;
  language: LanguageChoice;
  setTheme(theme: ThemeChoice): void;
  setLanguage(language: LanguageChoice): void;
}

const nothing = () => undefined;

export const SettingsContext = createContext<SettingsValue>({ theme: 'system', language: 'system', setTheme: nothing, setLanguage: nothing });

export const useSettings = (): SettingsValue => useContext(SettingsContext);
