// Shows the call screens over the app (Swift CallPresenter.swift): the incoming call while one rings, the call screen
// while one is on the screen and for a moment after its end, with Close. Full screen on a phone-wide window, a modal
// card on a wide one (a tablet, the web on a desktop).
import { Modal, StyleSheet, useWindowDimensions, View } from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';

import { layout } from '../../kit/navigation';
import { useModel } from '../modelContext';
import CallScreen from './CallScreen';
import EndedCall from './EndedCall';
import IncomingCall from './IncomingCall';

export default function CallPresenter() {
  const model = useModel();
  const { width } = useWindowDimensions();
  const center = model.callCenter;
  const id = center.shown;
  if (id === null || model.calls.call(id) === null) return null;
  const wide = layout(width) === 'split';
  // Escape (Swift Close's `.cancelAction`) or Android's back takes an ended call away; a ringing or active call stays, as
  // the Swift sheet and full-screen cover cannot be swiped away.
  const close = () => center.dismissEnded();
  const content =
    id === center.ringing ? (
      <IncomingCall key={id} id={id} />
    ) : (
      <View key={id} style={styles.fill}>
        <CallScreen id={id} />
        {id === center.ended ? <EndedCall /> : null}
      </View>
    );
  return (
    <Modal transparent visible animationType="none" onRequestClose={close}>
      {wide ? (
        <View style={[styles.fill, styles.dim]} testID="call-presenter">
          <View style={styles.card}>{content}</View>
        </View>
      ) : (
        // The call screens do not reach under the status bar and the home indicator: black behind them.
        <SafeAreaView style={[styles.fill, styles.black]} testID="call-presenter">
          {content}
        </SafeAreaView>
      )}
    </Modal>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  black: { backgroundColor: '#000000' },
  dim: { backgroundColor: 'rgba(0,0,0,0.4)', alignItems: 'center', justifyContent: 'center' },
  card: { width: 540, maxWidth: '90%', height: 640, maxHeight: '90%', borderRadius: 16, overflow: 'hidden' },
});
