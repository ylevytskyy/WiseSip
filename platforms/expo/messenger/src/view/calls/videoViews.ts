// The call screens' pictures on iOS and Android: the native views of wisesip-expo (the remote picture of a call and this
// side's camera). The web build uses videoViews.web.ts (no native module), so the module stays out of its bundle.
import type { ComponentType } from 'react';
import type { StyleProp, ViewStyle } from 'react-native';

export interface VideoViews {
  Remote: ComponentType<{ callId: string; scaling?: 'fill' | 'fit'; style?: StyleProp<ViewStyle> }>;
  Preview: ComponentType<{ style?: StyleProp<ViewStyle> }>;
}

let loaded: VideoViews | null = null;

/** The native views, loaded at the first call screen. */
export function videoViews(): VideoViews | null {
  if (!loaded) {
    // eslint-disable-next-line @typescript-eslint/no-require-imports -- the native module exists on iOS and Android only
    const m = require('wisesip-expo') as { WiseSipVideoView: VideoViews['Remote']; WiseSipPreviewView: VideoViews['Preview'] };
    loaded = { Remote: m.WiseSipVideoView, Preview: m.WiseSipPreviewView };
  }
  return loaded;
}
