// The new-chat sheet (Swift NewChatView.swift): an account (a choice when there are several), a number or address.
// `onOpen` gets the target to show: an existing chat, or a new one that the first message creates.
import { useState } from 'react';
import { Pressable, StyleSheet, Text, TextInput, View } from 'react-native';

import { ChatList, type ChatTarget, type NewChatRefusal, newChatRefusalKey } from '../../kit/chatList';
import { t } from '../../l10n/strings';
import { useModel } from '../modelContext';
import { useTheme } from '../theme';
import { FormSection, Sheet } from './Sheet';

export default function NewChatSheet({ onClose, onOpen }: { onClose: () => void; onOpen: (target: ChatTarget) => void }) {
  const model = useModel();
  const { colors } = useTheme();
  const profiles = model.store.profiles().sort((a, b) => a.user.localeCompare(b.user));
  const [user, setUser] = useState('');
  const [input, setInput] = useState('');
  const [refusal, setRefusal] = useState<NewChatRefusal | null>(null);
  const account = profiles.some((p) => p.user === user) ? user : (profiles[0]?.user ?? '');

  const start = () => {
    if (profiles.length === 0) return;
    const resolved = new ChatList(model.store).resolve(input, account);
    if (!resolved.ok) return setRefusal(resolved.reason);
    onClose();
    onOpen(resolved.value.target);
  };

  return (
    <Sheet
      title={t('newchat.title')}
      onDismiss={onClose}
      testID="new-chat-sheet"
      leading={{ title: t('newchat.cancel'), onPress: onClose, testID: 'new-chat-cancel' }}
      trailing={{ title: t('newchat.start'), onPress: start, disabled: profiles.length === 0, bold: true, testID: 'new-chat-start' }}
    >
      {profiles.length === 0 ? (
        <FormSection>
          <Text style={[styles.row, { color: colors.secondary }]}>{t('newchat.noaccount')}</Text>
        </FormSection>
      ) : (
        <FormSection>
          {profiles.length > 1 ? (
            <View style={[styles.pickerRow, { borderBottomColor: colors.separator }]}>
              <Text style={[styles.label, { color: colors.text }]}>{t('newchat.account')}</Text>
              <View style={styles.choices} accessibilityRole="radiogroup">
                {profiles.map((p) => {
                  const selected = p.user === account;
                  return (
                    <Pressable
                      key={p.user}
                      onPress={() => setUser(p.user)}
                      accessibilityRole="radio"
                      accessibilityState={{ selected }}
                      style={[styles.choice, { backgroundColor: selected ? colors.accent : colors.fill }]}
                      testID={`new-chat-account-${p.user}`}
                    >
                      <Text style={{ color: selected ? '#FFFFFF' : colors.text }}>{p.user}</Text>
                    </Pressable>
                  );
                })}
              </View>
            </View>
          ) : null}
          <TextInput
            value={input}
            onChangeText={setInput}
            placeholder={t('newchat.peer')}
            placeholderTextColor={colors.placeholder}
            autoCorrect={false}
            autoCapitalize="none"
            keyboardType="url"
            autoFocus
            onSubmitEditing={start}
            style={[styles.row, styles.input, { color: colors.text }]}
            accessibilityLabel={t('newchat.peer')}
            testID="new-chat-peer"
          />
          {refusal ? (
            <Text style={[styles.row, styles.refusal, { color: colors.red }]} testID="new-chat-refusal">
              {t(newChatRefusalKey(refusal))}
            </Text>
          ) : null}
        </FormSection>
      )}
    </Sheet>
  );
}

const styles = StyleSheet.create({
  row: { paddingHorizontal: 16, paddingVertical: 12, fontSize: 17 },
  input: { minHeight: 44 },
  refusal: { paddingTop: 0 },
  pickerRow: {
    flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 16, paddingVertical: 8,
    borderBottomWidth: StyleSheet.hairlineWidth, gap: 8, flexWrap: 'wrap',
  },
  label: { fontSize: 17 },
  choices: { flexDirection: 'row', gap: 6, flexWrap: 'wrap' },
  choice: { paddingHorizontal: 10, paddingVertical: 5, borderRadius: 8 },
});
