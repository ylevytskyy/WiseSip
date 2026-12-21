import { createContext, useContext, useEffect, useState, type ReactNode } from 'react';
import { Animated, Platform, Pressable, View } from 'react-native';
import { useTheme } from '../../design/theme';
import { layout } from '../../design/tokens';
import { panelWidth, type Panel } from './breakpoint';
import { panelTop, useInsets } from './insets';

/** True inside the narrow layout, where the stage fills the window and the panels slide over it. */
export const NarrowContext = createContext(false);
export const useNarrow = (): boolean => useContext(NarrowContext);

const slideMs = 180;

function Slide({ from, width, top, testID, children }: { from: 'left' | 'right'; width: number; top: number; testID: string; children: ReactNode }) {
  const theme = useTheme();
  const insets = useInsets();
  const side = from === 'left' ? insets.left : insets.right;
  const [x] = useState(() => new Animated.Value(from === 'left' ? -width : width));
  useEffect(() => {
    Animated.timing(x, { toValue: 0, duration: slideMs, useNativeDriver: Platform.OS !== 'web' }).start();
  }, [x]);
  const edge = from === 'left' ? { left: 0 } : { right: 0 };
  const hairline = { position: 'absolute', top: 0, bottom: 0, width: layout.hairline, backgroundColor: theme.hairline, [from === 'left' ? 'right' : 'left']: 0 } as const;
  return (
    <Animated.View
      testID={testID}
      style={[{ position: 'absolute', top, bottom: 0, width: width + side, paddingBottom: insets.bottom, backgroundColor: theme.panel, transform: [{ translateX: x }] }, edge]}
    >
      <View style={{ flex: 1, [from === 'left' ? 'paddingLeft' : 'paddingRight']: side }}>{children}</View>
      <View style={hairline} />
    </Animated.View>
  );
}

/** Panels over the stage with a dimmed scrim: the sidebar from the left (272), the inspector from the right (288). */
export function PanelLayer({ open, width, onClose, sidebar, inspector }: {
  open: Panel | null;
  width: number;
  onClose: () => void;
  sidebar: ReactNode;
  inspector: ReactNode;
}) {
  useEffect(() => {
    if (!open || Platform.OS !== 'web') return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);
  const top = panelTop(useInsets());
  if (!open) return null;
  // The scrim and the panel start under the two top buttons, so those stay in reach: the other one swaps the panel, the same one closes it.
  return (
    <>
      <Pressable testID="panel-scrim" accessibilityLabel="Close panel" onPress={onClose} style={{ position: 'absolute', top, left: 0, right: 0, bottom: 0, backgroundColor: 'rgba(0,0,0,0.4)' }} />
      {open === 'sidebar' ? (
        <Slide key="sidebar" from="left" top={top} width={panelWidth(width, layout.sidebarWidth)} testID="panel-sidebar">{sidebar}</Slide>
      ) : (
        <Slide key="inspector" from="right" top={top} width={panelWidth(width, layout.inspectorWidth)} testID="panel-inspector">{inspector}</Slide>
      )}
    </>
  );
}
