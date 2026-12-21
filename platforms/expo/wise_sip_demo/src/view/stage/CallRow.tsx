import { View } from 'react-native';
import { Avatar, AppText, Chip, PressableScale } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { radius, spacing } from '../../design/tokens';
import { t, type L10nKey } from '../../l10n/strings';
import { Peer } from '../../model/peer';
import { useNarrow } from '../layout/NarrowShell';
import type { Actions, CallAction, CallRowView } from '../state';
import { formatClock } from './clock';
import { StageGlass as Glass, useFlat, useStageInk } from './surface';

/** The words and colour of a call's chip (Swift CallRow.statusChip). */
export function statusChip(row: CallRowView, theme: ReturnType<typeof useTheme>): [L10nKey, string] {
  switch (row.phase) {
    case 'dialing': return ['callsStatusDialing', theme.cyan];
    case 'ringingOut': return ['callsStatusRinging', theme.cyan];
    case 'incoming': return ['callsStatusIncoming', theme.green];
    case 'active':
      if (row.mode === 'held') return ['callsModeHeld', theme.amber];
      if (row.remoteHeld) return ['callsStatusRemoteHeld', theme.amber];
      if (row.mode === 'merged') return ['callsModeMerged', theme.violet];
      return ['callsModePrivate', theme.green];
  }
}

function actionButton(action: CallAction, row: CallRowView, theme: ReturnType<typeof useTheme>): [IconName, L10nKey, string | undefined] {
  switch (action) {
    case 'answer': return ['phone.fill', 'stageIncomingAnswer', theme.green];
    case 'decline': return ['phone.down.fill', 'stageIncomingDecline', theme.red];
    case 'hold': return ['pause.fill', 'stageControlHold', undefined];
    case 'resume': return ['play.fill', 'stageControlResume', undefined];
    case 'split': return ['arrow.triangle.branch', 'callsActionSplit', undefined];
    case 'hangUp': return ['phone.down.fill', row.phase === 'active' ? 'stageControlEnd' : 'stageControlCancel', theme.red];
  }
}

/** A small bordered button with a symbol and a label (SwiftUI .bordered, .small). */
export function SmallButton({ symbol, title, tint: wanted, onPress, regular = false }: { symbol: IconName; title: string; tint?: string; onPress?: () => void; regular?: boolean }) {
  const theme = useTheme();
  const narrow = useNarrow();
  // Capture effect: the tinted .bordered fill is a material, which cacheDisplay draws grey (reference/audio-call.png: End is grey, not red).
  const tint = useFlat() ? undefined : wanted;
  const color = tint ?? theme.stageText;
  // The chips draw ~20 pt tall: on a phone the tap counts in the room above and below (the drawing stays).
  const slop = narrow ? { top: regular ? 12 : 13, bottom: regular ? 12 : 13, left: 6, right: 6 } : undefined;
  return (
    <PressableScale onPress={onPress} label={title} hitSlop={slop}>
      <View
        style={{
          flexDirection: 'row', alignItems: 'center', gap: 9, height: regular ? 20 : 18, paddingHorizontal: regular ? 8 : 7, borderRadius: 5,
          backgroundColor: tint ? withOpacity(tint, 0.2) : 'rgba(255,255,255,0.245)',
        }}
      >
        <Icon name={symbol} size={symbol === 'phone.down.fill' ? 14 : 11} color={color} weight="semibold" />
        <AppText size={regular ? 12.5 : 11.5} weight="semibold" color={color}>{title}</AppText>
      </View>
    </PressableScale>
  );
}

/** One call of one account as a card, with the buttons the board allows for it (Swift CallRowView). */
/** What a row's button does (Swift CallRowView.perform). */
function perform(action: CallAction, row: CallRowView, actions: Actions): void {
  switch (action) {
    case 'answer': return actions.answer(row.id, row.video);
    case 'decline': return actions.decline(row.id);
    case 'hold': return actions.hold(row.id);
    case 'resume': return actions.resume(row.id);
    case 'split': return actions.split(row.id);
    case 'hangUp': return actions.hangUp(row.id);
  }
}

export function CallRow({ row, actions }: { row: CallRowView; actions: Actions }) {
  const theme = useTheme();
  const ink = useStageInk();
  const peer = new Peer(row.peer);
  const [chipKey, chipTint] = statusChip(row, theme);
  return (
    <Glass testID="call-row" radius={radius.md} style={{ flexDirection: 'row', flexWrap: 'wrap', alignItems: 'center', columnGap: spacing.md, rowGap: spacing.sm, padding: spacing.md }}>
      <Avatar peer={peer} size={36} />
      <View style={{ gap: 2, flexShrink: 1 }}>
        <AppText size={13.5} weight="semibold" color={ink.text} lines={1}>{peer.name}</AppText>
        <View style={{ flexDirection: 'row', gap: 6 }}>
          <AppText size={10} color={ink.secondary} lines={1}>{row.accountLabel}</AppText>
          {row.elapsedSeconds !== undefined ? <AppText testID="call-clock" size={10} digits color={ink.secondary}>{formatClock(row.elapsedSeconds)}</AppText> : null}
        </View>
      </View>
      {/* The status and the buttons move together: they sit at the right, and wrap to a line of their own when the card is narrow. */}
      <View style={{ flexDirection: 'row', alignItems: 'center', columnGap: spacing.md, marginLeft: 'auto' }}>
        <View style={{ alignSelf: 'center' }}>
          <Chip text={t(chipKey)} tint={chipTint} />
        </View>
        {row.actions.map((action) => {
          const [symbol, key, tint] = actionButton(action, row, theme);
          return <SmallButton key={action} symbol={symbol} title={t(key)} tint={tint} onPress={() => perform(action, row, actions)} />;
        })}
      </View>
    </Glass>
  );
}
