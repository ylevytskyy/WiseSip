// The app's colours, light and dark (the iOS system colours the Swift Messenger draws with), and the scheme in force.
import { createContext, useContext } from 'react';

export interface Colors {
  /** A list or form screen (grouped background). */
  grouped: string;
  /** A row or card on `grouped`, and the conversation's background. */
  background: string;
  bar: string;
  text: string;
  secondary: string;
  placeholder: string;
  accent: string;
  separator: string;
  /** The search field and other filled fields. */
  fill: string;
  /** An incoming bubble (gray at 20%). */
  bubble: string;
  /** A system row (gray at 15%). */
  systemBubble: string;
  red: string;
  orange: string;
  /** The key-change banner (yellow at 20%). */
  banner: string;
  /** Behind a sheet. */
  dim: string;
}

export const LIGHT: Colors = {
  grouped: '#F2F2F7',
  background: '#FFFFFF',
  bar: '#F2F2F7',
  text: '#000000',
  secondary: '#6C6C70',
  placeholder: '#A0A0A6',
  accent: '#007AFF',
  separator: '#C6C6C8',
  fill: '#E3E3E8',
  bubble: 'rgba(142,142,147,0.2)',
  systemBubble: 'rgba(142,142,147,0.15)',
  red: '#FF3B30',
  orange: '#FF9500',
  banner: 'rgba(255,204,0,0.2)',
  dim: 'rgba(0,0,0,0.25)',
};

export const DARK: Colors = {
  grouped: '#000000',
  background: '#1C1C1E',
  bar: '#1C1C1E',
  text: '#FFFFFF',
  secondary: '#98989F',
  placeholder: '#6C6C70',
  accent: '#0A84FF',
  separator: '#38383A',
  fill: '#2C2C2E',
  bubble: 'rgba(142,142,147,0.3)',
  systemBubble: 'rgba(142,142,147,0.2)',
  red: '#FF453A',
  orange: '#FF9F0A',
  banner: 'rgba(255,214,10,0.2)',
  dim: 'rgba(0,0,0,0.5)',
};

export interface Theme {
  dark: boolean;
  colors: Colors;
}

export const ThemeContext = createContext<Theme>({ dark: false, colors: LIGHT });

export const useTheme = (): Theme => useContext(ThemeContext);
