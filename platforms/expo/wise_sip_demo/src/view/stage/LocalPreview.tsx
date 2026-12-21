import { Platform, View, type ViewStyle } from 'react-native';
import { AppText } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { radius, spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';
import type { CallView } from '../state';
import { useVideoViews } from './videoViews';

function placeholder(symbol: IconName, text: string) {
  return (
    <View style={{ alignItems: 'center', gap: spacing.xs }}>
      <Icon name={symbol} size={20} color="rgba(255,255,255,0.7)" />
      <AppText size={11} weight="medium" color="rgba(255,255,255,0.7)">{text}</AppText>
    </View>
  );
}

/** What this side sends, small, in the corner (Swift SelfView). The live camera picture comes with the native module. */
export function LocalPreview({ call }: { call: CallView }) {
  const views = useVideoViews();
  const narrow = useNarrow();
  const shadow = Platform.OS === 'web' ? ({ boxShadow: '0 6px 28px rgba(0,0,0,0.5)' } as ViewStyle) : { shadowColor: '#000', shadowOpacity: 0.5, shadowRadius: 14, shadowOffset: { width: 0, height: 6 } };
  // On a phone the preview shrinks to about 60 % so it leaves the stage centre and the control bar uncovered.
  const box = narrow ? { width: 106, height: 79 } : { width: 176, height: 132 };
  return (
    <View style={[box, { borderRadius: radius.lg }, shadow]} testID="local-preview" accessibilityLabel={t('stageSelfAccessibility')}>
      <View style={{ flex: 1, borderRadius: radius.lg, overflow: 'hidden', backgroundColor: 'rgb(26,26,26)', alignItems: 'center', justifyContent: 'center' }}>
        {views && call.cameraEnabled
          ? <views.Preview style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0 }} />
          : call.syntheticCall
          ? placeholder('circle.grid.3x3.fill', t('stageSelfTestPattern'))
          : !call.cameraEnabled
            ? placeholder('video.slash.fill', t('stageSelfCameraOff'))
            : null}
      </View>
      <View
        style={{
          position: 'absolute', left: 7, bottom: 7, paddingHorizontal: 7, paddingVertical: 3, borderRadius: 999,
          backgroundColor: 'rgba(0,0,0,0.55)',
        }}
      >
        <AppText size={10} weight="semibold" color="white">{t('stageSelfYou')}</AppText>
      </View>
      <View
        pointerEvents="none"
        style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0, borderRadius: radius.lg, borderWidth: 1, borderColor: 'rgba(255,255,255,0.22)' }}
      />
    </View>
  );
}
