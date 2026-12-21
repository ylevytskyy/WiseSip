import { Platform, type TextStyle } from 'react-native';

/** Spacing, corner radius and type tokens, ported from the Swift DesignTokens. */
export const spacing = { xxs: 4, xs: 6, sm: 8, md: 12, lg: 16, xl: 24 } as const;
export const radius = { sm: 8, md: 12, lg: 14 } as const;

/** The room the traffic lights need above a panel's first row (Swift Theme.titleBarInset). */
export const titleBarInset = 40;

/** Pane widths of the Swift ContentView; the stage keeps at least 440. */
export const layout = { sidebarWidth: 272, inspectorWidth: 288, stageMinWidth: 440, hairline: 1 } as const;

/** Web font stacks; native uses the platform's system font (iOS rounded comes from fontFamily 'System' below). */
export const fontStack = {
  system: '-apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui',
  rounded: 'ui-rounded, "SF Pro Rounded", -apple-system',
} as const;

export type Weight = 'regular' | 'medium' | 'semibold' | 'bold';
const weights: Record<Weight, TextStyle['fontWeight']> = { regular: '400', medium: '500', semibold: '600', bold: '700' };

export interface FontSpec {
  size: number;
  weight?: Weight;
  rounded?: boolean;
  /** monospacedDigit() */
  digits?: boolean;
  /** a monospaced face (design: .monospaced) */
  mono?: boolean;
}

/** The text style of a SwiftUI `.system(size:weight:design:)` font. */
export function font({ size, weight = 'regular', rounded = false, digits = false, mono = false }: FontSpec): TextStyle {
  const family: TextStyle =
    Platform.OS === 'web'
      ? { fontFamily: mono ? 'ui-monospace, "SF Mono", Menlo, monospace' : rounded ? fontStack.rounded : fontStack.system }
      : mono
        ? { fontFamily: Platform.OS === 'ios' ? 'Menlo' : 'monospace' }
        : {};
  return { fontSize: size, fontWeight: weights[weight], ...family, ...(digits ? { fontVariant: ['tabular-nums'] as const } : {}) };
}

/** Swift DesignTokens.Typography: title is 17 bold rounded; headline, subheadline, body and caption are macOS text styles. */
export const typography = {
  title: { size: 17, weight: 'bold', rounded: true },
  headline: { size: 13, weight: 'bold' },
  subheadline: { size: 11 },
  body: { size: 13 },
  caption: { size: 10 },
  monoDigit: { size: 13, digits: true },
} as const satisfies Record<string, FontSpec>;
