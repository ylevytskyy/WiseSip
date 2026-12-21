/** The window width, in points, from which the macOS three-pane window is shown (spec Scope 3). */
export const WIDE_MIN = 1000;

export type Panel = 'sidebar' | 'inspector';

export const isWide = (width: number): boolean => width >= WIDE_MIN;

/** The button of a panel: opens it, closes it when it is the open one, and swaps when the other is open (one at a time). */
export const togglePanel = (open: Panel | null, which: Panel): Panel | null => (open === which ? null : which);

/** A panel belongs to the narrow layout: crossing 1000 pt in either direction closes it. */
export const panelAfterResize = (open: Panel | null, from: number, to: number): Panel | null =>
  isWide(from) === isWide(to) ? open : null;

/** How wide a slide-over panel draws: the whole window up to 440 pt (the largest classic iPhone width), else its fixed width, capped by the window. */
export const panelWidth = (window: number, fixed: number): number => (window <= 440 ? window : Math.min(fixed, window));
