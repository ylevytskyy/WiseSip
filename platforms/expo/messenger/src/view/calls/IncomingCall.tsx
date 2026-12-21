// An incoming call (Swift WiseSipUI `IncomingCallView`): who calls, and the answers. It tells the automation that the
// incoming call screen is up (`screenObserver('incoming-call')`), as the Swift `CallScreen` does on appear.
import { useEffect, useState } from 'react';
import { StyleSheet, Text, View } from 'react-native';

import type { CallHandleID } from '../../kit/appEvent';
import { useModel } from '../modelContext';
import { Avatar, Backdrop, errorLine, RoundButton, useCallTitle } from './CallScreen';
import { callText } from './callTexts';

export default function IncomingCall({ id }: { id: CallHandleID }) {
  const model = useModel();
  const title = useCallTitle(id);
  const [error, setError] = useState<string | null>(null);
  const video = model.calls.call(id)?.hasVideo ?? false;

  useEffect(() => {
    model.screenObserver?.('incoming-call');
  }, [model]);

  const run = (command: () => Promise<void>) => {
    command().then(() => setError(null), (e: unknown) => setError(errorLine(e)));
  };

  return (
    <View style={styles.fill} testID="incoming-call">
      <Backdrop />
      <View style={styles.centre}>
        <Avatar name={title} size={112} />
        <Text style={styles.title} numberOfLines={1} testID="call-title">
          {title}
        </Text>
        <Text style={styles.subtitle} testID="incoming-kind">
          {callText(video ? 'incoming.video' : 'incoming.audio')}
        </Text>
      </View>
      {error ? (
        <Text style={styles.error} numberOfLines={1} testID="call-error">
          {error}
        </Text>
      ) : null}
      <View style={styles.buttons}>
        {video ? (
          <RoundButton
            icon="videocam"
            label={callText('incoming.answer_video')}
            fill="#34C759"
            size={56}
            onPress={() => run(() => model.callCenter.answer(id, true))}
            testID="incoming-answer-video"
          />
        ) : null}
        <RoundButton
          icon="call"
          label={callText('incoming.answer')}
          fill="#34C759"
          size={56}
          onPress={() => run(() => model.callCenter.answer(id, false))}
          testID="incoming-answer"
        />
        <RoundButton
          icon="call"
          down
          label={callText('incoming.decline')}
          fill="#FF3B30"
          size={56}
          onPress={() => run(() => model.callCenter.hangUp(id))}
          testID="incoming-decline"
        />
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1, overflow: 'hidden', backgroundColor: '#000000' },
  centre: { flex: 1, alignItems: 'center', justifyContent: 'center', gap: 10, paddingHorizontal: 20 },
  title: { color: '#FFFFFF', fontSize: 28, fontWeight: '700' },
  subtitle: { color: 'rgba(255,255,255,0.85)', fontSize: 16, fontWeight: '500' },
  error: { color: '#FFD60A', fontSize: 13, fontWeight: '500', textAlign: 'center', paddingBottom: 8 },
  buttons: { flexDirection: 'row', justifyContent: 'center', gap: 16, paddingBottom: 28 },
});
