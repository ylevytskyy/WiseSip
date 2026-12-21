import { View } from 'react-native';
import { AppText } from '../../design/components';
import { Icon } from '../../design/icons';
import { t } from '../../l10n/strings';
import type { ToastView } from '../state';
import { StageGlass as Glass, useStageInk } from './surface';

/** A short notice under the pane toggles; the model takes it away after 4 s (Swift StageView toast Label in a glass capsule). */
export function StageToast({ toast }: { toast?: ToastView }) {
  const ink = useStageInk();
  if (!toast) return null;
  const words = t(toast.key, ...toast.args);
  // Inert: touches go through to the call list under it. A screen reader reads it out as it appears.
  return (
    <View testID="toast-layer" pointerEvents="none" style={{ alignItems: 'center' }}>
      <View accessible accessibilityRole="alert" accessibilityLiveRegion="polite" accessibilityLabel={words} style={{ maxWidth: '100%' }}>
        <Glass testID="toast" radius={999} style={{ flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 14, paddingVertical: 9 }}>
          <Icon name={toast.symbol} size={12.5} color={ink.text} weight="medium" />
          <AppText size={12.5} weight="medium" color={ink.text} style={{ flexShrink: 1 }}>{words}</AppText>
        </Glass>
      </View>
    </View>
  );
}
