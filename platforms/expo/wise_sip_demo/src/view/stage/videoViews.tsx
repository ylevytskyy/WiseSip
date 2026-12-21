import { createContext, useContext, type ReactNode } from 'react';
import type { NativeVideoViews } from '../../phone/native';

const Context = createContext<NativeVideoViews | null>(null);

/** Gives the stage the native video views (iOS: WiseSipVideoView, WiseSipPreviewView); without it the stage draws its placeholders (the web). */
export function VideoViewsProvider({ value, children }: { value: NativeVideoViews | null; children: ReactNode }) {
  return <Context.Provider value={value}>{children}</Context.Provider>;
}

export const useVideoViews = (): NativeVideoViews | null => useContext(Context);
