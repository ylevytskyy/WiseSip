import type { ReactElement } from 'react';

import { WiseSipPreviewView, WiseSipVideoView } from '../views';

// The system boundary: the native view manager. A stand-in that is just its name, so an element says which native view it makes.
jest.mock('expo-modules-core', () => ({
  requireNativeViewManager: (module: string, view: string) => Object.assign(() => null, { displayName: `${module}.${view}` }),
}));

const nameOf = (element: ReactElement) => (element.type as unknown as { displayName: string }).displayName;

describe('the native video views', () => {
  it('makes the remote view the native WiseSipVideoView of the module, for the call given', () => {
    const element = WiseSipVideoView({ callId: '1001@127.0.0.1/1', style: { flex: 1 } }) as ReactElement<any>;
    expect(nameOf(element)).toBe('WiseSipExpo.WiseSipVideoView');
    expect(element.props.callId).toBe('1001@127.0.0.1/1');
    expect(element.props.style).toEqual({ flex: 1 });
  });

  it('fills the view unless told to fit the picture in it', () => {
    expect((WiseSipVideoView({ callId: 'c' }) as ReactElement<any>).props.scaling).toBe('fill');
    expect((WiseSipVideoView({ callId: 'c', scaling: 'fit' }) as ReactElement<any>).props.scaling).toBe('fit');
  });

  it('gives the number of pictures drawn, not the native event, to onFrameCount', () => {
    const seen: number[] = [];
    const element = WiseSipVideoView({ callId: 'c', onFrameCount: (n) => seen.push(n) }) as ReactElement<any>;
    element.props.onFrames({ nativeEvent: { count: 42 } });
    expect(seen).toEqual([42]);
  });

  it('makes the local view the native WiseSipPreviewView', () => {
    const element = WiseSipPreviewView({ style: { width: 120 } }) as ReactElement<any>;
    expect(nameOf(element)).toBe('WiseSipExpo.WiseSipPreviewView');
    expect(element.props.style).toEqual({ width: 120 });
  });
});
