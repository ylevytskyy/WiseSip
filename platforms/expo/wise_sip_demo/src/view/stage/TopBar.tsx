import { View } from 'react-native';
import { Avatar, AppText, Chip, PressableScale } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { useTheme } from '../../design/theme';
import { radius, spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { Peer } from '../../model/peer';
import { useNarrow } from '../layout/NarrowShell';
import type { Actions, ViewState } from '../state';
import { formatClock } from './clock';
import { StageGlass as Glass, useStageInk } from './surface';

function Toggle({ symbol, on, name, onPress }: { symbol: IconName; on: boolean; name: string; onPress?: () => void }) {
  const theme = useTheme();
  const ink = useStageInk();
  const narrow = useNarrow();
  // The 32×28 button is under Apple's 44 pt: on a phone the tap counts in the room around it (the drawing stays).
  const slop = narrow ? { top: 8, bottom: 8, left: 6, right: 6 } : undefined;
  return (
    <PressableScale label={name} onPress={onPress} hitSlop={slop}>
      <Glass radius={radius.sm} style={{ width: 32, height: 28, alignItems: 'center', justifyContent: 'center' }}>
        <Icon name={symbol} size={13} color={on ? ink.text : theme.secondary} weight="medium" />
      </Glass>
    </PressableScale>
  );
}

/** Over a running call: who, how long, and what the call carries (Swift CallHeader). */
function CallHeader({ state }: { state: ViewState }) {
  const theme = useTheme();
  const ink = useStageInk();
  const narrow = useNarrow();
  const { call } = state;
  const peer = new Peer(call.peer ?? '?');
  const video = call.status.kind === 'active' && call.status.video;
  return (
    <Glass testID="call-header" radius={999} style={{ flexDirection: 'row', alignItems: 'center', gap: 9, paddingLeft: 5, paddingRight: 10, paddingVertical: 5, alignSelf: 'flex-start', flexShrink: 1, minWidth: 0, maxWidth: '100%', overflow: 'hidden' }}>
      <Avatar peer={peer} size={24} />
      <AppText size={13} weight="semibold" color={ink.text} lines={1} style={{ maxWidth: 160, flexShrink: 1 }}>{peer.name}</AppText>
      {call.elapsedSeconds !== undefined ? (
        <AppText testID="call-clock" size={13} weight="medium" digits color={ink.secondary}>{formatClock(call.elapsedSeconds)}</AppText>
      ) : null}
      {call.muted ? <Icon name="mic.slash.fill" size={11} color={theme.red} weight="bold" /> : null}
      {/* The chips go first when the bar is short: the capsule clips them from the right and never reaches the toggles. */}
      <View style={{ flexDirection: 'row', gap: spacing.xs, flexShrink: 1, minWidth: 0, overflow: 'hidden' }}>
        {/* On a phone the resolution chip costs the name and the clock: only the audio codec stays. */}
        {video && !narrow ? <Chip text="H.264 · 640×480" tint={theme.cyan} /> : null}
        <Chip text="G.711" tint={theme.violet} />
      </View>
    </Glass>
  );
}

/** The two pane toggles and, over a running call, the call header between them (Swift PanelToggles + CallHeader). */
export function TopBar({ state, showHeader, actions }: { state: ViewState; showHeader: boolean; actions: Actions }) {
  const { showSidebar, showInspector } = state.window;
  // The room for the macOS traffic lights is only there in the three-pane window.
  const narrow = useNarrow();
  return (
    <View style={{ flexDirection: 'row', alignItems: 'center', height: 28 }}>
      <View style={{ marginLeft: showSidebar || narrow ? 0 : 68 }}>
        <Toggle symbol="sidebar.left" on={showSidebar} name={t('stageToggleDialerName')} onPress={() => actions.toggleSidebar()} />
      </View>
      <View style={{ flex: 1, minWidth: 0, marginHorizontal: 18, alignItems: 'flex-start' }}>
        {showHeader ? <CallHeader state={state} /> : null}
      </View>
      <Toggle symbol="sidebar.right" on={showInspector} name={t('stageToggleInspectorName')} onPress={() => actions.toggleInspector()} />
    </View>
  );
}
