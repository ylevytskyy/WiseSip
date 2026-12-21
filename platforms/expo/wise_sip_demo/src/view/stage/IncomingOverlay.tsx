import { Platform, View, type ViewStyle } from 'react-native';
import { useFlat } from './surface';
import { AppText, Avatar, PressableScale, PulseRings } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { Peer } from '../../model/peer';
import type { Actions, ViewState } from '../state';

function AnswerButton({ symbol, label, fill, onPress }: { symbol: IconName; label: string; fill: string; onPress?: () => void }) {
  const theme = useTheme();
  return (
    <PressableScale label={label} onPress={onPress}>
      <View style={{ minWidth: 54, alignItems: 'center', gap: 5 }}>
        <View style={{ width: 66, height: 46, borderRadius: 23, backgroundColor: fill, alignItems: 'center', justifyContent: 'center' }}>
          <Icon name={symbol} size={22} color="white" weight="semibold" />
        </View>
        <AppText size={10} weight="medium" color={theme.stageSecondaryText} lines={1}>{label}</AppText>
      </View>
    </PressableScale>
  );
}

/** Swift IncomingCallOverlay: a ringing call turns the whole window to it, with the panes under it dimmed and blocked. */
export function IncomingOverlay({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  const flat = useFlat();
  const row = state.call.rows.find((r) => r.phase === 'incoming');
  if (!row) return null;
  const peer = new Peer(row.peer);
  // Flat capture only: the thin material as cacheDisplay draws it (no blur), a grey at 40 %, fitted to the pixels of the dimmed panes
  // in incoming.png against idle.png (dark theme only; the light theme has no picture of a ringing call yet). By default the
  // material is Swift's .ultraThinMaterial, here the backdrop blur below, with the stage tint on top.
  const material = flat && theme.scheme === 'dark' ? 'rgba(41,41,41,0.4)' : 'transparent';
  const blur = Platform.OS === 'web' && !flat ? ({ backdropFilter: 'blur(20px)' } as ViewStyle) : null;
  return (
    <View
      testID="incomingoverlay"
      accessibilityViewIsModal
      style={[{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, alignItems: 'center', justifyContent: 'center', backgroundColor: material }, blur]}
    >
      {/* Swift: theme.stage.opacity(0.35) over the thin material. */}
      <View style={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, backgroundColor: withOpacity(theme.stage, 0.35) }} />
      <View style={{ padding: 40, alignItems: 'center', gap: spacing.md }}>
        <View style={{ width: 240, height: 230, alignItems: 'center', justifyContent: 'center' }}>
          <PulseRings color={theme.green} size={120} />
          <Avatar peer={peer} size={120} />
        </View>
        <AppText size={32} weight="bold" rounded lines={1} style={{ marginBottom: -2 }}>{peer.name}</AppText>
        {peer.address !== peer.name ? <AppText size={14} tone="secondary" lines={1}>{peer.address}</AppText> : null}
        <AppText size={13} weight="medium" tone="secondary" lines={1}>{t('stageIncomingToAccount', row.accountLabel)}</AppText>
        <View style={{ flexDirection: 'row', alignItems: 'center', gap: 7 }}>
          <Icon name={row.video ? 'video.fill' : 'phone.fill'} size={17} color={theme.secondary} />
          <AppText size={14} weight="medium" tone="secondary">{t(row.video ? 'stageIncomingVideoCall' : 'stageIncomingAudioCall')}</AppText>
        </View>
        <View style={{ flexDirection: 'row', alignItems: 'flex-start', gap: 30, paddingTop: 22 }}>
          <AnswerButton symbol="phone.down.fill" label={t('stageIncomingDecline')} fill={theme.red} onPress={() => actions.decline(row.id)} />
          <AnswerButton symbol="phone.fill" label={t('stageIncomingAudioOnly')} fill={withOpacity(theme.green, 0.65)} onPress={() => actions.answer(row.id, false)} />
          <AnswerButton symbol="video.fill" label={t('stageIncomingAnswer')} fill={theme.green} onPress={() => actions.answer(row.id, true)} />
        </View>
      </View>
    </View>
  );
}
