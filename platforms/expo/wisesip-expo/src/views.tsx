import type { ComponentType } from 'react';
import type { StyleProp, ViewStyle } from 'react-native';
import { requireNativeViewManager } from 'expo-modules-core';

import type { CallId } from './types';

export interface WiseSipVideoViewProps {
  /** The call whose remote pictures are drawn. */
  callId: CallId;
  /** `fill` (the default): the picture covers the view, cropped; `fit`: all of it, with bars (Swift WiseSipUI's VideoView). */
  scaling?: VideoScaling;
  style?: StyleProp<ViewStyle>;
  /** Called about once a second with the number of pictures this view has drawn since it began showing the call. */
  onFrameCount?: (count: number) => void;
}

export type VideoScaling = 'fill' | 'fit';

export interface WiseSipPreviewViewProps {
  style?: StyleProp<ViewStyle>;
}

interface NativeVideoProps {
  callId: CallId;
  scaling: VideoScaling;
  style?: StyleProp<ViewStyle>;
  onFrames?: (event: { nativeEvent: { count: number } }) => void;
}

const NativeVideoView: ComponentType<NativeVideoProps> = requireNativeViewManager('WiseSipExpo', 'WiseSipVideoView');
const NativePreviewView: ComponentType<WiseSipPreviewViewProps> = requireNativeViewManager('WiseSipExpo', 'WiseSipPreviewView');

/** The remote picture of a call (Swift: an `AVSampleBufferDisplayLayer` fed by `Call.videoFrames`), aspect fill or fit. */
export function WiseSipVideoView({ callId, scaling = 'fill', style, onFrameCount }: WiseSipVideoViewProps) {
  return (
    <NativeVideoView
      callId={callId}
      scaling={scaling}
      style={style}
      onFrames={onFrameCount ? (event) => onFrameCount(event.nativeEvent.count) : undefined}
    />
  );
}

/** The local camera, mirrored, aspect fill; with synthetic media (no camera) a test-pattern tile, as the macOS demo shows. */
export function WiseSipPreviewView({ style }: WiseSipPreviewViewProps) {
  return <NativePreviewView style={style} />;
}
