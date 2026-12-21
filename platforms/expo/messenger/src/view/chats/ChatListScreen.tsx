// The chat list (Swift ChatListView.swift): search, unread badges, a new-chat sheet. Picking a chat marks it read and
// shows its conversation.
import Ionicons from '@expo/vector-icons/Ionicons';
import { useState } from 'react';
import { FlatList, Pressable, StyleSheet, Text, TextInput, View } from 'react-native';

import { ChatList, type ChatRow, type ChatTarget } from '../../kit/chatList';
import { t } from '../../l10n/strings';
import { useModel } from '../modelContext';
import { useRoute } from '../routeStore';
import { useTheme } from '../theme';
import NewChatSheet from './NewChatSheet';
import { appLocale } from './texts';

export default function ChatListScreen() {
  const model = useModel();
  const routes = useRoute();
  const { colors } = useTheme();
  const [search, setSearch] = useState('');
  const [showsNewChat, setShowsNewChat] = useState(false);

  const list = new ChatList(model.store, { yesterday: t('list.yesterday'), locale: appLocale() });
  const rows = list.rows(search);
  const hasChats = model.store.chats('').length > 0;

  /** Selecting a chat: mark it read, then show it. */
  const open = (target: ChatTarget) => {
    const chat = model.store.chat(target.user, target.peer);
    if (chat) model.chat.markRead(chat);
    routes.update((route) => {
      route.section = 'chats';
      route.chat = target;
      route.showsContact = false;
    });
  };

  return (
    <View style={[styles.fill, { backgroundColor: colors.grouped }]} testID="chat-list">
      <View style={styles.toolbar}>
        <Pressable
          onPress={() => setShowsNewChat(true)}
          accessibilityRole="button"
          accessibilityLabel={t('list.new')}
          testID="new-chat"
          hitSlop={8}
          style={[styles.round, { backgroundColor: colors.background }]}
        >
          <Ionicons name="create-outline" size={22} color={colors.text} />
        </Pressable>
      </View>
      <Text style={[styles.title, { color: colors.text }]} accessibilityRole="header">
        {t('chats.title')}
      </Text>
      <View style={[styles.search, { backgroundColor: colors.fill }]}>
        <Ionicons name="search" size={18} color={colors.secondary} />
        <TextInput
          value={search}
          onChangeText={setSearch}
          placeholder={t('list.search')}
          placeholderTextColor={colors.secondary}
          style={[styles.searchInput, { color: colors.text }]}
          autoCorrect={false}
          autoCapitalize="none"
          accessibilityLabel={t('list.search')}
          testID="chat-search"
        />
      </View>
      {rows.length === 0 ? (
        <View style={styles.empty} testID="chat-list-empty">
          <Ionicons name="chatbubbles-outline" size={44} color={colors.secondary} />
          <Text style={[styles.emptyTitle, { color: colors.text }]}>{t(hasChats ? 'list.noresults' : 'list.empty')}</Text>
          {hasChats ? null : <Text style={[styles.emptyHint, { color: colors.secondary }]}>{t('list.empty.hint')}</Text>}
        </View>
      ) : (
        <FlatList
          data={rows}
          keyExtractor={(row) => String(row.chat.id)}
          style={styles.fill}
          contentContainerStyle={styles.listContent}
          renderItem={({ item, index }) => (
            <Row row={item} first={index === 0} last={index === rows.length - 1} onPress={() => open(item.target)} />
          )}
        />
      )}
      {showsNewChat ? <NewChatSheet onClose={() => setShowsNewChat(false)} onOpen={open} /> : null}
    </View>
  );
}

function Row({ row, first, last, onPress }: { row: ChatRow; first: boolean; last: boolean; onPress: () => void }) {
  const { colors } = useTheme();
  return (
    <Pressable
      onPress={onPress}
      accessibilityRole="button"
      testID={`chat-row-${row.peer}`}
      style={[
        styles.row,
        { backgroundColor: colors.background },
        first && styles.firstRow,
        last && styles.lastRow,
      ]}
    >
      <View style={[styles.rowInner, !last && { borderBottomColor: colors.separator, borderBottomWidth: StyleSheet.hairlineWidth }]}>
        <View style={styles.rowText}>
          <Text style={[styles.rowTitle, { color: colors.text }]} numberOfLines={1}>
            {row.title}
          </Text>
          <Text style={[styles.rowLast, { color: colors.secondary }]} numberOfLines={1}>
            {row.lastMessage}
          </Text>
        </View>
        <View style={styles.rowTrailing}>
          <Text style={[styles.rowTime, { color: colors.secondary }]}>{row.time}</Text>
          {row.badge !== null ? (
            <View style={[styles.badge, { backgroundColor: colors.accent }]} testID={`badge-${row.peer}`}>
              <Text style={styles.badgeText}>{row.badge}</Text>
            </View>
          ) : null}
        </View>
      </View>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  toolbar: { flexDirection: 'row', justifyContent: 'flex-end', paddingHorizontal: 16, paddingTop: 8 },
  round: { width: 40, height: 40, borderRadius: 20, alignItems: 'center', justifyContent: 'center' },
  title: { fontSize: 34, fontWeight: '700', paddingHorizontal: 20, paddingTop: 4 },
  search: {
    flexDirection: 'row', alignItems: 'center', gap: 6, marginHorizontal: 16, marginTop: 10, marginBottom: 10,
    paddingHorizontal: 10, borderRadius: 12, height: 40,
  },
  searchInput: { flex: 1, fontSize: 17, height: 40 },
  empty: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 8, paddingHorizontal: 24, paddingBottom: 80 },
  emptyTitle: { fontSize: 20, fontWeight: '600', textAlign: 'center' },
  emptyHint: { fontSize: 15, textAlign: 'center' },
  listContent: { paddingHorizontal: 16, paddingBottom: 20 },
  row: { paddingLeft: 16 },
  firstRow: { borderTopLeftRadius: 12, borderTopRightRadius: 12 },
  lastRow: { borderBottomLeftRadius: 12, borderBottomRightRadius: 12 },
  rowInner: { flexDirection: 'row', alignItems: 'flex-start', paddingVertical: 11, paddingRight: 16 },
  rowText: { flex: 1, gap: 2 },
  rowTitle: { fontSize: 17, fontWeight: '600' },
  rowLast: { fontSize: 15 },
  rowTrailing: { alignItems: 'flex-end', gap: 4, marginLeft: 8 },
  rowTime: { fontSize: 12 },
  badge: { minWidth: 20, paddingHorizontal: 6, paddingVertical: 2, borderRadius: 10, alignItems: 'center' },
  badgeText: { color: '#FFFFFF', fontSize: 11, fontWeight: '700' },
});
