import { requireNativeModule } from 'expo-modules-core';

import { createPhone, type NativeWiseSip } from './phone';

export * from './types';
export { WiseSipVideoView, WiseSipPreviewView, type VideoScaling, type WiseSipVideoViewProps, type WiseSipPreviewViewProps } from './views';
export { createPhone, type NativeWiseSip, type NativeRegistrationChange, type NativeCallEvent, type NativeCallInfo, type NativeMessageEvent, type NativeWiseSipMessaging, type NativeWiseSipIce, type NativeSendFailure } from './phone';

/** `WiseSipPhone`, `WiseSipMessaging` and `WiseSipIce` (platforms/expo/wise_sip_demo/src/phone/types.ts), over the native module (iOS: the Swift SDK compiled into the pod). */
export const WiseSipExpo = createPhone(requireNativeModule<NativeWiseSip>('WiseSipExpo'));
export default WiseSipExpo;
