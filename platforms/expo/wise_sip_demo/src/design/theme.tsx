import { createContext, useContext, type ReactNode } from 'react';
import { dark, palettes, type Palette } from './palette';

const ThemeContext = createContext<Palette>(dark);

export type ThemeMode = 'dark' | 'light';

/** Injects the palette of the chosen appearance (Swift ThemeEnvironmentView). */
export function ThemeProvider({ mode, children }: { mode: ThemeMode; children: ReactNode }) {
  return <ThemeContext.Provider value={palettes[mode]}>{children}</ThemeContext.Provider>;
}

export function useTheme(): Palette {
  return useContext(ThemeContext);
}
