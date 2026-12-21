import * as Clipboard from 'expo-clipboard';
import { Pressable, ScrollView, View } from 'react-native';
import { AppText } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { useTheme } from '../../design/theme';
import { radius, spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';
import type { Actions, LogEntryView, LogKind } from '../state';

/** A report line is long: the event's words stay, its counters go to the call report (Swift LogRow.text). */
export function logText(text: string): string {
  const cut = text.indexOf(': ENDED ');
  return cut < 0 ? text : text.slice(0, cut);
}

function LogRow({ entry }: { entry: LogEntryView }) {
  const theme = useTheme();
  const looks: Record<LogKind, [IconName, string]> = {
    info: ['circle.fill', theme.gray],
    registration: ['antenna.radiowaves.left.and.right', theme.green],
    call: ['phone.fill', theme.cyan],
    hold: ['pause.fill', theme.amber],
    warning: ['exclamationmark.triangle.fill', theme.amber],
    error: ['xmark.octagon.fill', theme.red],
  };
  const [symbol, tint] = looks[entry.kind];
  return (
    <View style={{ flexDirection: 'row', alignItems: 'flex-start', gap: 7 }}>
      <View style={{ width: 12, height: 14, alignItems: 'center', justifyContent: 'center' }}>
        <Icon name={symbol} size={entry.kind === 'info' ? 5 : 9} color={tint} weight="bold" />
      </View>
      <View style={{ flex: 1 }}>
        <AppText size={11.5} style={{ lineHeight: 14 }}>{logText(entry.text)}</AppText>
        <AppText testID="event-time" size={9.5} mono tone="tertiary" tracking={0.1} style={{ lineHeight: 12 }}>{entry.time}</AppText>
      </View>
    </View>
  );
}

/** The phone's events: a header with the count, copy and clear, and the list in an inset well (Swift EventLogView). */
export function EventsLog({ log, actions }: { log: LogEntryView[]; actions: Actions }) {
  const theme = useTheme();
  const narrow = useNarrow();
  const empty = log.length === 0;
  // 13 pt wide buttons, 6.5 apart: on a phone each side of the gap is split so neither slop steals the other's taps.
  const button = (symbol: IconName, label: string, onPress?: () => void, first = false) => (
    <Pressable
      accessibilityLabel={label}
      disabled={empty}
      onPress={onPress}
      hitSlop={narrow ? { top: 14, bottom: 14, left: first ? 28 : 3, right: first ? 3 : 28 } : undefined}
      style={{ width: 13, alignItems: 'center', opacity: empty ? 0.3 : 1 }}
    >
      <Icon name={symbol} size={12} color={theme.secondary} />
    </Pressable>
  );
  return (
    <View style={{ flex: 1, gap: spacing.xs - 1 }}>
      <View style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.xs, height: 16 }}>
        <AppText size={13} weight="semibold">{t('inspectorEventsTitle')}</AppText>
        <View testID="events-count" style={{ paddingHorizontal: spacing.xs, paddingVertical: 1.5, borderRadius: 999, backgroundColor: theme.controlFill }}>
          <AppText size={10} weight="semibold" digits style={{ lineHeight: 12 }}>{String(log.length)}</AppText>
        </View>
        <View style={{ flex: 1 }} />
        <View style={{ flexDirection: 'row', gap: 6.5 }}>
          {/* Swift logText: one line per event, its time and its whole text (the report line too). */}
          {button('doc.on.doc', t('inspectorCopyEvents'), () => void Clipboard.setStringAsync(log.map((e) => e.time + ' ' + e.text).join('\n')).catch(() => undefined), true)}
          {button('trash', t('inspectorClearEvents'), () => actions.clearLog())}
        </View>
      </View>
      <View style={{ flex: 1, backgroundColor: theme.input, borderColor: theme.hairline, borderWidth: 1, borderRadius: radius.md, overflow: 'hidden' }}>
        <ScrollView contentContainerStyle={{ padding: 9, paddingTop: 10, paddingRight: 36, gap: 7 }}>
          {log.map((entry) => (
            <LogRow key={entry.id} entry={entry} />
          ))}
        </ScrollView>
      </View>
    </View>
  );
}
