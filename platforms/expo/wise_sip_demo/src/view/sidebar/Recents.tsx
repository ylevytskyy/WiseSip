import { ScrollView, View } from 'react-native';
import { AppText, PressableScale, SectionHeader } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { useTheme } from '../../design/theme';
import { radius, spacing, typography } from '../../design/tokens';
import { Peer } from '../../model/peer';
import { t } from '../../l10n/strings';
import type { RecentView, ViewState } from '../state';

function clock(seconds: number): string {
  const h = Math.floor(seconds / 3600);
  const m = Math.floor((seconds % 3600) / 60);
  const s = seconds % 60;
  const two = (n: number) => String(n).padStart(2, '0');
  return h > 0 ? h + ':' + two(m) + ':' + two(s) : m + ':' + two(s);
}

function RecentRow({ record, canRedial, onRedial }: { record: RecentView; canRedial: boolean; onRedial?: (id: number) => void }) {
  const theme = useTheme();
  const o = record.outcome;
  const out = record.direction === 'outgoing';
  const look: { symbol: IconName; tint: string; text: string } =
    o.kind === 'answered' ? { symbol: out ? 'arrow.up.right' : 'arrow.down.left', tint: theme.secondary, text: clock(o.seconds) }
    : o.kind === 'missed' ? { symbol: 'phone.arrow.down.left', tint: theme.red, text: t('recentsOutcomeMissed') }
    : o.kind === 'declined' ? { symbol: 'phone.down', tint: theme.amber, text: t('recentsOutcomeDeclined') }
    : o.kind === 'cancelled' ? { symbol: 'arrow.up.right', tint: theme.secondary, text: t('recentsOutcomeCancelled') }
    : { symbol: 'exclamationmark.triangle', tint: theme.amber, text: o.why };
  const peer = new Peer(record.peer);
  return (
    <PressableScale
      disabled={!canRedial}
      onPress={() => onRedial?.(record.id)}
      style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.sm, paddingHorizontal: spacing.sm, paddingVertical: 5, borderRadius: radius.sm }}
    >
      <View style={{ width: 16, alignItems: 'center' }}>
        <Icon name={look.symbol} size={11} color={look.tint} weight="semibold" />
      </View>
      <View style={{ flex: 1 }}>
        <AppText size={12.5} weight="medium" color={o.kind === 'missed' ? theme.red : undefined} lines={1}>{peer.name}</AppText>
        <AppText size={10.5} tone="secondary" lines={1}>{look.text + ' · ' + record.time}</AppText>
      </View>
      <Icon name={record.video ? 'video.fill' : 'phone.fill'} size={11} color="rgba(255,255,255,0.2)" />
    </PressableScale>
  );
}

/** Swift RecentsView: the calls of this session, newest first. */
export function Recents({ recents, canRedial = false, onRedial }: { recents: ViewState['recents']; canRedial?: boolean; onRedial?: (id: number) => void }) {
  const theme = useTheme();
  return (
    <View style={{ flex: 1, gap: spacing.xs }}>
      <SectionHeader
        title={t('recentsTitle')}
        trailing={recents.missedCount > 0 ? t('recentsMissedCount', recents.missedCount) : undefined}
        trailingColor={theme.red}
      />
      {recents.records.length === 0 ? (
        <AppText {...typography.caption} tone="tertiary" align="center" style={{ marginTop: -1 }}>{t('recentsEmpty')}</AppText>
      ) : (
        <ScrollView showsVerticalScrollIndicator={false} contentContainerStyle={{ gap: 2 }}>
          {recents.records.map((r) => (
            <RecentRow key={r.id} record={r} canRedial={canRedial} onRedial={onRedial} />
          ))}
        </ScrollView>
      )}
    </View>
  );
}
