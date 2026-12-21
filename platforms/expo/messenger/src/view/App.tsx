import Ionicons from '@expo/vector-icons/Ionicons';
import { StatusBar } from 'expo-status-bar';
import { useMemo, useState } from 'react';
import { Pressable, StyleSheet, Text, useColorScheme, useWindowDimensions, View } from 'react-native';
import { SafeAreaProvider, SafeAreaView } from 'react-native-safe-area-context';

import { layout, sections, showsSidebar, type Section } from '../kit/navigation';
import { getLanguage, type L10nKey, t } from '../l10n/strings';
import ChatListScreen from './chats/ChatListScreen';
import ContactInfo from './chats/ContactInfo';
import ConversationScreen from './chats/ConversationScreen';
import CallHistory from './calls/CallHistory';
import CallPresenter from './calls/CallPresenter';
import Settings from './settings/Settings';
import { useRoute } from './routeStore';
import { useModel } from './modelContext';
import { DARK, LIGHT, ThemeContext, useTheme } from './theme';

const TITLES: Record<Section, L10nKey> = { chats: 'tab.chats', calls: 'tab.calls', settings: 'tab.settings' };
const ICONS: Record<Section, keyof typeof Ionicons.glyphMap> = {
  chats: 'chatbubbles',
  calls: 'call',
  settings: 'settings',
};

/** The Calls and Settings sections' screens (Swift `Navigation.Section.screen`). */
function SectionScreen({ section }: { section: Exclude<Section, 'chats'> }) {
  return section === 'calls' ? <CallHistory /> : <Settings />;
}

/** Narrow window: the section screen (Chats pushes the conversation over its list) above a tab bar. */
function TabShell() {
  const { colors } = useTheme();
  const routes = useRoute();
  const { section, chat } = routes.route;
  const select = (s: Section) =>
    routes.update((route) => {
      // Tapping the selected Chats tab goes back to the list, as a navigation stack's tab does.
      if (s === route.section) route.chat = null;
      route.section = s;
    });
  return (
    <SafeAreaView style={[styles.fill, { backgroundColor: colors.grouped }]} edges={['top', 'left', 'right']}>
      <View style={styles.fill}>
        {section === 'chats' ? (
          chat ? <ConversationScreen key={`${chat.user}\n${chat.peer}`} target={chat} showsBack /> : <ChatListScreen />
        ) : (
          <SectionScreen section={section} />
        )}
      </View>
      <SafeAreaView
        edges={['bottom', 'left', 'right']}
        style={[styles.tabBar, { backgroundColor: colors.bar, borderTopColor: colors.separator }]}
        testID="tab-bar"
        accessibilityRole="tablist"
      >
        {sections.map((s) => {
          const color = s === section ? colors.accent : colors.secondary;
          return (
            <Pressable
              key={s}
              style={styles.tab}
              onPress={() => select(s)}
              accessibilityRole="tab"
              accessibilityState={{ selected: s === section }}
              testID={`tab-${s}`}
            >
              <Ionicons name={ICONS[s]} size={24} color={color} />
              <Text style={[styles.tabLabel, { color }]}>{t(TITLES[s])}</Text>
            </Pressable>
          );
        })}
      </SafeAreaView>
    </SafeAreaView>
  );
}

/**
 * The sidebar button's words (show, hide). Swift's NavigationSplitView draws the system's own button, so the Swift
 * sources have no string to generate them from: these are the system's wording.
 */
const SIDEBAR_LABELS = { en: ['Show Sidebar', 'Hide Sidebar'], uk: ['Показати бічну панель', 'Сховати бічну панель'] } as const;

/** Wide window: a sidebar with the three sections, the section's screen, and for Chats the conversation beside the list. */
function SplitShell() {
  const { colors } = useTheme();
  const routes = useRoute();
  const { section, chat } = routes.route;
  const { width, height } = useWindowDimensions();
  // Hidden at first on a portrait window (Swift's automatic split style); the button shows or hides it, until a turn.
  const automatic = showsSidebar(width, height);
  const [choice, setChoice] = useState<{ automatic: boolean; shown: boolean } | null>(null);
  const sidebarShown = choice !== null && choice.automatic === automatic ? choice.shown : automatic;
  const toggle = (
    <Pressable
      onPress={() => setChoice({ automatic, shown: !sidebarShown })}
      accessibilityRole="button"
      accessibilityLabel={SIDEBAR_LABELS[getLanguage() === 'uk' ? 'uk' : 'en'][sidebarShown ? 1 : 0]}
      accessibilityState={{ expanded: sidebarShown }}
      testID="sidebar-toggle"
      hitSlop={8}
      style={[styles.toggle, { backgroundColor: colors.background }]}
    >
      <Ionicons name="browsers-outline" size={20} color={colors.text} />
    </Pressable>
  );
  return (
    <SafeAreaView style={[styles.fill, styles.row, { backgroundColor: colors.grouped }]}>
      {sidebarShown ? <View
        style={[styles.sidebar, { backgroundColor: colors.bar, borderRightColor: colors.separator }]}
        testID="sidebar"
        accessibilityRole="tablist"
      >
        {sections.map((s) => {
          const selected = s === section;
          return (
            <Pressable
              key={s}
              style={[styles.sidebarItem, selected && { backgroundColor: colors.accent }]}
              onPress={() => routes.update((route) => void (route.section = s))}
              accessibilityRole="tab"
              accessibilityState={{ selected }}
              testID={`sidebar-${s}`}
            >
              <Ionicons name={ICONS[s]} size={20} color={selected ? '#FFFFFF' : colors.accent} />
              <Text style={[styles.sidebarLabel, { color: selected ? '#FFFFFF' : colors.text }]}>{t(TITLES[s])}</Text>
            </Pressable>
          );
        })}
      </View> : null}
      {section === 'chats' ? (
        <>
          <View style={[styles.column, { borderRightColor: colors.separator }]}>
            <ChatListScreen />
            {toggle}
          </View>
          <View style={[styles.fill, { backgroundColor: colors.background }]} testID="detail">
            {chat ? (
              <ConversationScreen key={`${chat.user}\n${chat.peer}`} target={chat} showsBack={false} />
            ) : (
              <View style={styles.placeholder}>
                <Text style={[styles.emptyHint, { color: colors.secondary }]}>{t('destination.placeholder')}</Text>
              </View>
            )}
          </View>
        </>
      ) : (
        <>
          {/* The section's screen in the content column, an empty detail beside it (Swift's split view). */}
          <View style={[styles.column, { borderRightColor: colors.separator }]}>
            <SectionScreen section={section} />
            {toggle}
          </View>
          <View style={[styles.fill, { backgroundColor: colors.background }]} />
        </>
      )}
    </SafeAreaView>
  );
}

/**
 * The app's shell: tabs on a narrow window, a split view on a wide one (src/kit/navigation.ts), in the appearance chosen
 * in Settings (the launch's for an automated run), over which the call screens show.
 */
export default function App() {
  const { width } = useWindowDimensions();
  const model = useModel();
  const system = useColorScheme();
  const appearance = model.appearance;
  const dark = appearance === 'system' ? system === 'dark' : appearance === 'dark';
  const theme = useMemo(() => ({ dark, colors: dark ? DARK : LIGHT }), [dark]);
  const Shell = layout(width) === 'tabs' ? TabShell : SplitShell;
  return (
    <ThemeContext.Provider value={theme}>
      <SafeAreaProvider>
        <StatusBar style={dark ? 'light' : 'dark'} />
        <Shell />
        <ContactSheet />
        <CallPresenter />
      </SafeAreaProvider>
    </ThemeContext.Provider>
  );
}

function ContactSheet() {
  const routes = useRoute();
  const chat = routes.route.chat;
  return chat && routes.route.showsContact ? <ContactInfo key={`${chat.user}\n${chat.peer}`} target={chat} /> : null;
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  row: { flexDirection: 'row' },
  emptyHint: { fontSize: 15, textAlign: 'center' },
  placeholder: { flex: 1, alignItems: 'center', justifyContent: 'center', padding: 20 },
  tabBar: { flexDirection: 'row', borderTopWidth: StyleSheet.hairlineWidth },
  tab: { flex: 1, alignItems: 'center', paddingTop: 6, paddingBottom: 4, gap: 2 },
  tabLabel: { fontSize: 10, fontWeight: '500' },
  sidebar: { width: 200, paddingTop: 16, paddingHorizontal: 10, gap: 2, borderRightWidth: StyleSheet.hairlineWidth },
  sidebarItem: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 12, paddingVertical: 10, borderRadius: 8 },
  sidebarLabel: { fontSize: 17 },
  column: { width: 380, borderRightWidth: StyleSheet.hairlineWidth },
  toggle: { position: 'absolute', top: 8, left: 16, width: 40, height: 40, borderRadius: 20, alignItems: 'center', justifyContent: 'center' },
});
