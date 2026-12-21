// Who a chat is with, the name the user gives them (shown wherever the app shows the peer) and the safety number of the
// peer's key, to compare outside the app (Swift ContactInfoView.swift). The number is known once an encrypted message
// has come or gone.
import Ionicons from '@expo/vector-icons/Ionicons';
import { useEffect, useRef, useState } from 'react';
import { Platform, StyleSheet, Text, TextInput, View } from 'react-native';

import type { ChatTarget } from '../../kit/chatList';
import { t } from '../../l10n/strings';
import { useModel } from '../modelContext';
import { useRoute } from '../routeStore';
import { useTheme } from '../theme';
import { FormSection, Sheet } from './Sheet';

export const MONOSPACE = Platform.select({ ios: 'Menlo', android: 'monospace', default: 'ui-monospace, Menlo, Consolas, monospace' });

export default function ContactInfo({ target }: { target: ChatTarget }) {
  const model = useModel();
  const routes = useRoute();
  const { colors } = useTheme();
  const [name, setName] = useState(() => model.store.name(target.user, target.peer) ?? '');
  const latest = useRef(name);
  const edit = (text: string) => {
    latest.current = text;
    setName(text);
  };

  const trust = model.chat.trust(target.user, target.peer);
  const safetyNumber = trust.kind === 'unknown' ? null : trust.safetyNumber;

  // However the sheet goes (Done, a tap beside it, Escape, another chat), the name is kept.
  useEffect(() => () => model.chat.setName(latest.current, target.user, target.peer), [model, target.user, target.peer]);

  const close = () => routes.update((route) => void (route.showsContact = false));

  return (
    <Sheet
      title={t('contact.title')}
      onDismiss={close}
      testID="contact-info"
      trailing={{ title: t('contact.done'), onPress: close, bold: true, testID: 'contact-done' }}
    >
      <FormSection footer={t('contact.name.hint')}>
        <View style={[styles.peerRow, { borderBottomColor: colors.separator }]}>
          <Ionicons name="person-circle-outline" size={28} color={colors.accent} />
          <Text style={[styles.peer, { color: colors.text }]} testID="contact-peer">
            {target.peer}
          </Text>
        </View>
        <TextInput
          value={name}
          onChangeText={edit}
          onSubmitEditing={() => model.chat.setName(name, target.user, target.peer)}
          placeholder={t('contact.name')}
          placeholderTextColor={colors.placeholder}
          autoCorrect={false}
          style={[styles.field, { color: colors.text }]}
          accessibilityLabel={t('contact.name')}
          testID="contact-name"
        />
      </FormSection>
      <FormSection header={t('contact.number')} footer={t('contact.hint')}>
        {safetyNumber !== null ? (
          <Text selectable style={[styles.number, { color: colors.text, fontFamily: MONOSPACE }]} testID="contact-safety-number">
            {safetyNumber}
          </Text>
        ) : (
          <Text style={[styles.field, { color: colors.secondary }]} testID="contact-no-number">
            {t('contact.none')}
          </Text>
        )}
      </FormSection>
    </Sheet>
  );
}

const styles = StyleSheet.create({
  peerRow: {
    flexDirection: 'row', alignItems: 'center', gap: 12, paddingHorizontal: 16, paddingVertical: 10,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  peer: { fontSize: 17, fontWeight: '600' },
  field: { fontSize: 17, paddingHorizontal: 16, paddingVertical: 12, minHeight: 44 },
  number: { fontSize: 17, lineHeight: 24, paddingHorizontal: 16, paddingVertical: 12 },
});
