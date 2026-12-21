// The call log, newest first (Swift CallHistoryView.swift). A row, or its "Call back" button (Swift's swipe action), calls
// the peer back from the same account with the same kind of call; while that dial is on its way the rows are disabled.
import Ionicons from '@expo/vector-icons/Ionicons';
import { useState } from 'react';
import { FlatList, Pressable, StyleSheet, Text, View } from 'react-native';

import { CallCenter } from '../../kit/callCenter';
import { type CallRecord, callDirection, callTitle } from '../../kit/models';
import { type L10nKey, t } from '../../l10n/strings';
import { AlertDialog } from '../chats/Sheet';
import { appLocale } from '../chats/texts';
import { useModel } from '../modelContext';
import { useTheme } from '../theme';

const DIRECTION_KEYS: Record<ReturnType<typeof callDirection>, L10nKey> = {
  incoming: 'calls.incoming',
  outgoing: 'calls.outgoing',
  missed: 'calls.missed',
};

/** "Incoming · Video · 1:05" (no duration for a call that never connected). */
function detailText(record: CallRecord): string {
  const parts = [t(DIRECTION_KEYS[callDirection(record)]), t(record.video ? 'calls.video' : 'calls.voice')];
  if (record.duration > 0) parts.push(CallCenter.durationText(record.duration));
  return parts.join(' · ');
}

/** Swift `.dateTime.day().month().hour().minute()`. */
function startText(ms: number): string {
  return new Intl.DateTimeFormat(appLocale(), { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' }).format(ms);
}

export default function CallHistory() {
  const model = useModel();
  const { colors } = useTheme();
  const [failed, setFailed] = useState(false);
  const records = model.store.calls();
  const chats = model.store.chats('');

  const callBack = (record: CallRecord) => {
    model.callBack(record).catch(() => setFailed(true));
  };

  return (
    <View style={[styles.fill, { backgroundColor: colors.grouped }]} testID="call-history">
      <Text style={[styles.title, { color: colors.text }]} accessibilityRole="header">
        {t('tab.calls')}
      </Text>
      {records.length === 0 ? (
        <View style={styles.empty} testID="call-history-empty">
          <Ionicons name="call-outline" size={44} color={colors.secondary} />
          <Text style={[styles.emptyTitle, { color: colors.text }]}>{t('calls.empty')}</Text>
          <Text style={[styles.emptyHint, { color: colors.secondary }]}>{t('calls.empty.hint')}</Text>
        </View>
      ) : (
        <FlatList
          data={records}
          keyExtractor={(record) => String(record.id)}
          style={styles.fill}
          contentContainerStyle={styles.listContent}
          renderItem={({ item, index }) => {
            const missed = callDirection(item) === 'missed';
            const last = index === records.length - 1;
            const direction = callDirection(item);
            return (
              <Pressable
                onPress={() => callBack(item)}
                disabled={model.dialing}
                accessibilityRole="button"
                accessibilityHint={t('calls.callback')}
                accessibilityState={{ disabled: model.dialing }}
                testID={`call-record-${item.id}`}
                style={[styles.row, { backgroundColor: colors.background }, index === 0 && styles.firstRow, last && styles.lastRow]}
              >
                <View style={[styles.rowInner, !last && { borderBottomColor: colors.separator, borderBottomWidth: StyleSheet.hairlineWidth }]}>
                  <Ionicons
                    name={direction === 'missed' ? 'call' : 'call-outline'}
                    size={20}
                    color={missed ? colors.red : colors.secondary}
                    style={direction === 'missed' ? styles.down : undefined}
                    testID={`call-direction-${direction}`}
                  />
                  <View style={styles.rowText}>
                    <Text style={[styles.rowTitle, { color: missed ? colors.red : colors.text }]} numberOfLines={1} testID="call-record-title">
                      {callTitle(item, chats)}
                    </Text>
                    <Text style={[styles.rowDetail, { color: colors.secondary }]} numberOfLines={1} testID="call-record-detail">
                      {detailText(item)}
                    </Text>
                    <Text style={[styles.rowTime, { color: colors.secondary }]} numberOfLines={1}>
                      {startText(item.start)}
                    </Text>
                  </View>
                  <Pressable
                    onPress={() => callBack(item)}
                    disabled={model.dialing}
                    accessibilityRole="button"
                    accessibilityLabel={t('calls.callback')}
                    hitSlop={8}
                    testID={`call-back-${item.id}`}
                  >
                    <Ionicons name={item.video ? 'videocam-outline' : 'call-outline'} size={22} color={model.dialing ? colors.secondary : colors.accent} />
                  </Pressable>
                </View>
              </Pressable>
            );
          }}
        />
      )}
      {failed ? (
        <AlertDialog title={t('calls.failed.title')} message={t('calls.callback.failed')} button={t('calls.ok')} onClose={() => setFailed(false)} />
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  title: { fontSize: 34, fontWeight: '700', paddingHorizontal: 20, paddingTop: 52, paddingBottom: 10 },
  empty: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 8, paddingHorizontal: 24, paddingBottom: 80 },
  emptyTitle: { fontSize: 20, fontWeight: '600', textAlign: 'center' },
  emptyHint: { fontSize: 15, textAlign: 'center' },
  listContent: { paddingHorizontal: 16, paddingBottom: 20 },
  row: { paddingLeft: 16 },
  firstRow: { borderTopLeftRadius: 12, borderTopRightRadius: 12 },
  lastRow: { borderBottomLeftRadius: 12, borderBottomRightRadius: 12 },
  rowInner: { flexDirection: 'row', alignItems: 'center', gap: 12, paddingVertical: 10, paddingRight: 16 },
  rowText: { flex: 1, gap: 2 },
  rowTitle: { fontSize: 17, fontWeight: '600' },
  rowDetail: { fontSize: 15, fontVariant: ['tabular-nums'] },
  rowTime: { fontSize: 13, marginTop: 1 },
  down: { transform: [{ rotate: '135deg' }] },
});
