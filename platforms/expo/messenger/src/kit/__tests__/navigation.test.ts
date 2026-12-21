// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/NavigationTests.swift (case names kept).
// Swift decides by the horizontal size class; here the window width against SPLIT_MIN stands in for it.
import { layout, sections, showsSidebar, SPLIT_MIN } from '../navigation';

describe('Navigation', () => {
  it('compactWidthIsTabsWithChatsCallsSettingsInThatOrder', () => {
    expect(layout(390)).toBe('tabs');
    expect(layout(SPLIT_MIN - 1)).toBe('tabs');
    expect(sections).toEqual(['chats', 'calls', 'settings']);
  });

  it('regularWidthIsSplit', () => {
    expect(layout(SPLIT_MIN)).toBe('split');
    expect(layout(1180)).toBe('split');
  });

  it('portraitSplitHidesTheSidebar', () => {
    // Swift's NavigationSplitView in its automatic style: an iPad in portrait shows the content and detail columns,
    // the sidebar behind its button; in landscape (and a desktop window) all three.
    expect(showsSidebar(834, 1194)).toBe(false);
    expect(showsSidebar(1194, 834)).toBe(true);
    expect(showsSidebar(1180, 760)).toBe(true);
    expect(showsSidebar(1024, undefined)).toBe(true);
  });

  it('noSizeClassIsSplit', () => {
    // No known width (Swift: macOS reports no size class).
    expect(layout(undefined)).toBe('split');
  });
});
