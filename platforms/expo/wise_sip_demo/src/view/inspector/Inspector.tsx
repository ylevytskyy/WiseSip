import { View } from 'react-native';
import { AppText } from '../../design/components';
import { useTheme } from '../../design/theme';
import { spacing, titleBarInset } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';
import { isCallActive, type Actions, type ViewState } from '../state';
import { EventsLog } from './EventsLog';
import { MediaCard, StatsPanel } from './QualityCards';

/** The right panel: the running call in numbers, and everything the phone reported (Swift InspectorView). */
export function Inspector({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  const narrow = useNarrow();
  // Swift: the cards of a call while the stage's call is answered; before the first poll, and for a preview call, they show dashes.
  const inCall = isCallActive(state.call);
  const video = state.call.status.kind === 'active' && state.call.status.video;
  return (
    <View
      testID="inspector"
      style={{ flex: 1, backgroundColor: theme.panel, gap: spacing.md, paddingHorizontal: 14, paddingTop: 14, paddingBottom: spacing.md - 1 }}
    >
      <AppText size={13} weight="semibold" style={{ marginTop: narrow ? 0 : titleBarInset - 26, lineHeight: 16 }}>{t('inspectorCallQuality')}</AppText>
      {inCall ? <StatsPanel stats={state.stats ?? { rates: [] }} video={video} /> : <MediaCard synthetic={state.dialer.syntheticSource} />}
      <EventsLog log={state.log} actions={actions} />
    </View>
  );
}
