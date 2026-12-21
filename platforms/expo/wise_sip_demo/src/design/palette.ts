/** Converts the 0...1 channels the Swift ThemePalette is written in to an 8-bit rgba string. */
function rgba(r: number, g: number, b: number, a = 1): string {
  return 'rgba(' + [r, g, b].map((c) => Math.round(c * 255)).join(',') + ',' + a + ')';
}
const white = (a: number) => rgba(1, 1, 1, a);
const black = (a: number) => rgba(0, 0, 0, a);

/** Semantic colours for one appearance; ported from the Swift ThemePalette. */
export interface Palette {
  scheme: 'dark' | 'light';
  stage: string;
  panel: string;
  card: string;
  cardHover: string;
  input: string;
  hairline: string;
  controlFill: string;
  violet: string;
  cyan: string;
  green: string;
  red: string;
  amber: string;
  /** Brand gradient colours, top-leading to bottom-trailing. */
  brand: [string, string];
  /** Text on the stage and the glass over it (Swift ThemePalette.stageText / stageSecondaryText). */
  stageText: string;
  stageSecondaryText: string;
  /** SwiftUI's .primary, .secondary, .tertiary and .gray as macOS draws them. */
  primary: string;
  secondary: string;
  tertiary: string;
  gray: string;
  /** Stand-in for the glass material (macOS Liquid Glass has no web twin); tuned against the reference pictures. */
  glass: string;
}

export const dark: Palette = {
  scheme: 'dark',
  stage: rgba(0.035, 0.04, 0.065),
  panel: rgba(0.07, 0.075, 0.105),
  card: white(0.055),
  cardHover: white(0.09),
  input: black(0.28),
  hairline: white(0.09),
  controlFill: white(0.09),
  violet: rgba(0.51, 0.43, 1.0),
  cyan: rgba(0.16, 0.82, 0.94),
  green: rgba(0.2, 0.8, 0.4),
  red: rgba(1.0, 0.29, 0.26),
  amber: rgba(1.0, 0.72, 0.22),
  brand: [rgba(0.51, 0.43, 1.0), rgba(0.16, 0.82, 0.94)],
  stageText: white(0.95),
  stageSecondaryText: white(0.62),
  primary: white(0.85),
  secondary: white(0.55),
  tertiary: white(0.25),
  gray: rgba(0.557, 0.557, 0.576),
  glass: white(0.1),
};

export const light: Palette = {
  scheme: 'light',
  stage: rgba(0.945, 0.952, 0.972),
  panel: rgba(0.975, 0.978, 0.99),
  card: white(0.88),
  cardHover: black(0.05),
  input: black(0.045),
  hairline: black(0.1),
  controlFill: black(0.065),
  violet: rgba(0.4, 0.31, 0.9),
  cyan: rgba(0.04, 0.58, 0.72),
  green: rgba(0.1, 0.62, 0.28),
  red: rgba(0.84, 0.17, 0.16),
  amber: rgba(0.78, 0.48, 0.02),
  brand: [rgba(0.4, 0.31, 0.9), rgba(0.04, 0.58, 0.72)],
  stageText: black(0.88),
  stageSecondaryText: black(0.58),
  primary: black(0.85),
  secondary: black(0.5),
  tertiary: black(0.26),
  gray: rgba(0.557, 0.557, 0.576),
  glass: white(0.55),
};

export const palettes = { dark, light } as const;

/** The same colour at another opacity; `color` is one of the rgba strings above. */
export function withOpacity(color: string, opacity: number): string {
  const m = /^rgba\((\d+),(\d+),(\d+),([\d.]+)\)$/.exec(color);
  if (!m) throw new Error('not an rgba colour: ' + color);
  return 'rgba(' + m[1] + ',' + m[2] + ',' + m[3] + ',' + Math.round(Number(m[4]) * opacity * 1000) / 1000 + ')';
}
