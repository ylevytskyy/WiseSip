// The text field, the byte counter and the send button (Swift Composer.swift). The rules are `ComposerState` and
// `sendKeyAction`: on the web Return sends and Shift-Return adds a line; on a touch keyboard Return adds a line and the
// button sends.
import Ionicons from '@expo/vector-icons/Ionicons';
import { useState } from 'react';
import { Platform, Pressable, StyleSheet, Text, TextInput, type TextInputKeyPressEvent, View } from 'react-native';

import { ComposerState, sendKeyAction, textLimitBytes } from '../../kit/conversation';
import { t } from '../../l10n/strings';
import { keyPlatform } from '../../phone';
import { useTheme } from '../theme';

const LINE = 20;
const PADDING = 8;

interface Props {
  text: string;
  onChangeText: (text: string) => void;
  /** The most bytes the account takes (`ChatService.textLimit`). */
  limit?: number;
  send: () => void;
}

export default function Composer({ text, onChangeText, limit = textLimitBytes, send }: Props) {
  const { colors } = useTheme();
  const state = new ComposerState(text, limit);
  const [contentHeight, setContentHeight] = useState(LINE);
  const left = state.bytesLeft;
  // 1 to 5 lines: the typed lines, or the wrapped height the field reports. A web field reports at least its own height
  // (scrollHeight), which would only ever grow it, so there the typed lines count.
  const wrapped = Platform.OS === 'web' ? 0 : Math.round(contentHeight / LINE);
  const lines = Math.min(5, Math.max(1, text.split('\n').length, wrapped));

  const onKeyPress = (event: TextInputKeyPressEvent) => {
    const native = event.nativeEvent as TextInputKeyPressEvent['nativeEvent'] & { shiftKey?: boolean };
    if (native.key !== 'Enter' || sendKeyAction({ shift: !!native.shiftKey }, keyPlatform) !== 'send') return;
    event.preventDefault(); // the field adds no line
    if (state.canSend) send();
  };

  return (
    <View style={styles.composer} testID="composer">
      {left !== null ? (
        <Text style={[styles.caption, { color: left < 0 ? colors.red : colors.secondary }]} testID="bytes-left">
          {t('conv.bytesleft', left)}
        </Text>
      ) : null}
      {state.isTooLong ? (
        <Text style={[styles.caption, { color: colors.red }]} testID="too-long">
          {t('conv.toolong')}
        </Text>
      ) : null}
      <View style={styles.row}>
        <TextInput
          value={text}
          onChangeText={onChangeText}
          placeholder={t('conv.placeholder')}
          placeholderTextColor={colors.placeholder}
          multiline
          onKeyPress={onKeyPress}
          onContentSizeChange={(e) => setContentHeight(e.nativeEvent.contentSize.height)}
          style={[
            styles.field,
            { color: colors.text, borderColor: colors.separator, backgroundColor: colors.background, height: lines * LINE + 2 * PADDING },
          ]}
          accessibilityLabel={t('conv.placeholder')}
          testID="composer-field"
        />
        <Pressable
          onPress={send}
          disabled={!state.canSend}
          accessibilityRole="button"
          accessibilityLabel={t('conv.send')}
          accessibilityState={{ disabled: !state.canSend }}
          testID="composer-send"
        >
          <Ionicons name="arrow-up-circle" size={32} color={state.canSend ? colors.accent : colors.secondary} />
        </Pressable>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  composer: { padding: 8, gap: 4, alignItems: 'stretch' },
  caption: { fontSize: 12, alignSelf: 'flex-end' },
  row: { flexDirection: 'row', alignItems: 'flex-end', gap: 8 },
  field: {
    flex: 1, fontSize: 17, lineHeight: LINE, paddingHorizontal: 8, paddingVertical: PADDING, borderWidth: StyleSheet.hairlineWidth,
    borderRadius: 6,
  },
});
