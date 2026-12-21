import { View } from 'react-native';
import { useTheme } from '../../design/theme';
import { spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import type { Actions, ViewState } from '../state';
import { CallRow, SmallButton } from './CallRow';

/** Every account's call, one card each, with the Merge calls button above them when two or more can join (Swift CallListView). */
export function CallList({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  return (
    <View style={{ width: '100%', maxWidth: 560, gap: spacing.sm, alignItems: 'stretch' }}>
      {state.call.canMerge ? (
        <View style={{ alignSelf: 'center' }}>
          <SmallButton regular symbol="arrow.triangle.merge" title={t('callsActionMerge')} tint={theme.cyan} onPress={() => actions.merge()} />
        </View>
      ) : null}
      {state.call.rows.map((row) => (
        <CallRow key={row.id} row={row} actions={actions} />
      ))}
    </View>
  );
}
