// How the app lays out its three sections (Swift MessengerKit/Navigation.swift): a tab bar on a narrow window,
// a sidebar with the sections beside the section screen otherwise.

export type Layout = 'tabs' | 'split';
export type Section = 'chats' | 'calls' | 'settings';

/** The sections, in the order of the tab bar and of the sidebar. */
export const sections: readonly Section[] = ['chats', 'calls', 'settings'];

/**
 * The window width, in points, from which the split layout is shown. It stands in for Swift's regular horizontal
 * size class: every iPhone in portrait (up to 440 pt) and a phone-sized web window get tabs; an iPad (744 pt and up in
 * portrait) and a desktop browser get the split view.
 */
export const SPLIT_MIN = 700;

/** Tabs below SPLIT_MIN; split from it, and when the width is not known (Swift: no size class, as on macOS). */
export function layout(width: number | undefined): Layout {
  return width !== undefined && width < SPLIT_MIN ? 'tabs' : 'split';
}

/**
 * Whether the split view shows its sidebar at first (Swift's NavigationSplitView, automatic style): not on a portrait
 * window (an iPad held upright shows the list and the conversation, the sections behind the sidebar button), else yes.
 */
export function showsSidebar(width: number, height: number | undefined): boolean {
  return height === undefined || width >= height;
}
