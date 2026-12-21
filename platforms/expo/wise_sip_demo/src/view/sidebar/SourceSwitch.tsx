import { View } from 'react-native';
import { AppText, PressableScale } from '../../design/components';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';

/** Swift SourcePicker: a two-segment control (macOS draws it 239 wide and 22 high), camera and microphone or the test pattern. */
export function SourceSwitch({ synthetic, enabled, onSelect }: { synthetic: boolean; enabled: boolean; onSelect?: (synthetic: boolean) => void }) {
  const theme = useTheme();
  const narrow = useNarrow();
  const selectedFill = theme.scheme === 'dark' ? 'rgb(86,87,93)' : 'rgb(255,255,255)';
  const segment = (label: string, selected: boolean, value: boolean) => (
    <PressableScale
      disabled={!enabled}
      onPress={() => onSelect?.(value)}
      style={{ flex: 1, alignItems: 'center', justifyContent: 'center', paddingBottom: 2, borderRadius: 5, backgroundColor: selected ? selectedFill : 'transparent' }}
    >
      <AppText size={12} weight="medium" style={{ color: withOpacity(theme.secondary, 0.78), opacity: enabled ? 1 : 1 }} lines={1}>
        {label}
      </AppText>
    </PressableScale>
  );
  return (
    <View
      accessibilityLabel={t('sourcePickerLabel')}
      style={{
        minHeight: 22, ...(narrow ? { alignSelf: 'stretch' as const } : { width: 239 }), flexDirection: 'row', padding: 0, borderRadius: 6, borderWidth: 1, borderColor: theme.hairline,
        backgroundColor: withOpacity(theme.panel === theme.panel ? theme.controlFill : theme.controlFill, 0.6),
      }}
    >
      {segment(t('sourceCameraAndMic'), !synthetic, false)}
      {segment(t('sourceTestPattern'), synthetic, true)}
    </View>
  );
}
