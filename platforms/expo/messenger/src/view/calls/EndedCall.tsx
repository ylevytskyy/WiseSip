// The Close button over a call that has just ended (Swift `CloseButton` in CallPresenter.swift): it takes the ended call
// off the screen before its 3 s are up. Its appearing and going are what the automation waits for
// (`screenObserver('ended-call')`, `('ended-call-gone')`), as the Swift button's onAppear and onDisappear.
import { useEffect } from 'react';
import { StyleSheet, View } from 'react-native';

import { t } from '../../l10n/strings';
import { useModel } from '../modelContext';
import { RoundButton } from './CallScreen';

export default function EndedCall() {
  const model = useModel();

  useEffect(() => {
    model.screenObserver?.('ended-call');
    return () => model.screenObserver?.('ended-call-gone');
  }, [model]);

  return (
    <View style={styles.overlay} pointerEvents="box-none" testID="ended-call">
      <RoundButton icon="close" label={t('calls.close')} size={56} onPress={() => model.callCenter.dismissEnded()} testID="ended-close" />
    </View>
  );
}

const styles = StyleSheet.create({
  overlay: { position: 'absolute', left: 0, right: 0, bottom: 28, alignItems: 'center' },
});
