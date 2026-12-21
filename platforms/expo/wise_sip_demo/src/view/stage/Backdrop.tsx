import { View } from 'react-native';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';

/**
 * Theme-adaptive stage backdrop with two soft lights of the brand's colours (Swift Backdrop). The reference pictures draw
 * the two circles without the blur, so none is applied.
 */
export function Backdrop({ width, height }: { width: number; height: number }) {
  const theme = useTheme();
  const d = Math.max(width, height);
  const circle = (size: number, cx: number, cy: number, color: string) => (
    <View
      style={{
        position: 'absolute', left: cx - size / 2, top: cy - size / 2, width: size, height: size, borderRadius: size / 2,
        backgroundColor: color,
      }}
    />
  );
  return (
    <View style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0, backgroundColor: theme.stage, overflow: 'hidden' }} pointerEvents="none">
      {circle(d * 0.7, width * 0.2, height * 0.12, withOpacity(theme.violet, 0.28))}
      {circle(d * 0.6, width * 0.88, height * 0.92, withOpacity(theme.cyan, 0.16))}
    </View>
  );
}
