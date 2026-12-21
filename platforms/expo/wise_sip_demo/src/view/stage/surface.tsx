import { createContext, useContext, type ReactNode } from 'react';
import { Platform, View, type StyleProp, type ViewStyle } from 'react-native';
import { useTheme } from '../../design/theme';

/**
 * Whether the window draws as the in-app capture (NSView cacheDisplay) does (query capture=flat). cacheDisplay drops only
 * glass/material, blur, shadows, the video layer and vibrancy; every flat-only difference is one of these, and the default
 * render follows Swift. The flat differences, all in src/view/stage:
 *
 *   file                  flat draws                              because cacheDisplay drops
 *   surface.tsx           no glass fill, no hairline outline      glass material
 *   IncomingOverlay.tsx   grey 40 % (dark) instead of the blur    the thin material and its blur
 *   ControlBar.tsx        no drop shadow                          shadows
 *   CallRow.tsx           End and other tinted buttons grey       the material fill of a tinted .bordered button
 *   AudioCallView.tsx     hold notice text black                  vibrancy (labels draw as plain black)
 */
const FlatContext = createContext(false);
export const FlatProvider = FlatContext.Provider;
export const useFlat = (): boolean => useContext(FlatContext);

/** The colours of text on the stage and on the glass over it. */
export function useStageInk(): { text: string; secondary: string; flat: boolean } {
  const theme = useTheme();
  return { text: theme.stageText, secondary: theme.stageSecondaryText, flat: useFlat() };
}

/** Swift .glass(in:): the translucent fill and a hairline outline that takes no room; nothing in a flat capture (glass material is dropped). */
export function StageGlass({ radius, style, testID, children }: { radius: number; style?: StyleProp<ViewStyle>; testID?: string; children?: ReactNode }) {
  const theme = useTheme();
  const flat = useFlat();
  if (flat) return <View testID={testID} style={[{ borderRadius: radius }, style]}>{children}</View>;
  const blur = Platform.OS === 'web' ? ({ backdropFilter: 'blur(20px)' } as ViewStyle) : null;
  return (
    <View testID={testID} style={[{ backgroundColor: theme.glass, borderRadius: radius }, blur, style]}>
      {children}
      <View
        pointerEvents="none"
        style={{ position: 'absolute', left: 0, top: 0, right: 0, bottom: 0, borderRadius: radius, borderWidth: 1, borderColor: theme.hairline }}
      />
    </View>
  );
}
