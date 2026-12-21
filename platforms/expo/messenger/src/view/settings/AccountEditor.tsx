// Adds an account (`profile` null) or edits one (Swift AccountEditorView.swift). Saves through `AccountService`; the
// form's rules (defaults, the port that follows the transport, the UDP warning, validation in order) are `AccountForm`'s.
import Ionicons from '@expo/vector-icons/Ionicons';
import { getDocumentAsync } from 'expo-document-picker';
import { useReducer, useState } from 'react';
import { Pressable, StyleSheet, Switch, Text, TextInput, View } from 'react-native';

import { AccountForm, formErrorText, type FormTransport } from '../../kit/accountForm';
import { saveErrorText } from '../../kit/accountService';
import type { AccountProfile } from '../../kit/models';
import { t } from '../../l10n/strings';
import { FormSection, Sheet } from '../chats/Sheet';
import { useModel } from '../modelContext';
import { type Colors, useTheme } from '../theme';

const TRANSPORTS: FormTransport[] = ['tls', 'tcp', 'udp'];

export default function AccountEditor({ profile, onClose }: { profile: AccountProfile | null; onClose: () => void }) {
  const model = useModel();
  const { colors } = useTheme();
  const [form] = useState(() => (profile ? AccountForm.fromProfile(profile) : new AccountForm()));
  const [, redraw] = useReducer((n: number) => n + 1, 0);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const change = (edit: (form: AccountForm) => void) => {
    edit(form);
    redraw();
  };

  const save = () => {
    const others = model.store.profiles().filter((p) => p.user !== profile?.user).map((p) => p.user);
    const problem = form.validate(others);
    if (problem !== null) {
      setError(formErrorText(problem));
      return;
    }
    setSaving(true);
    let target: AccountProfile;
    if (profile) {
      target = { ...profile };
      form.apply(target);
    } else {
      target = form.makeProfile();
    }
    model.accounts.save(target, form.password, { editing: profile !== null }).then(
      () => {
        setSaving(false);
        onClose();
      },
      (e: unknown) => {
        setSaving(false);
        setError(saveErrorText(e));
      },
    );
  };

  const chooseCA = async () => {
    const importCA = model.importCA;
    try {
      const picked = await getDocumentAsync({ copyToCacheDirectory: true, multiple: false });
      if (picked.canceled) return;
      const asset = picked.assets[0];
      if (!importCA || !asset) throw new Error('no CA import here');
      const name = await importCA({ uri: asset.uri, name: asset.name });
      change((f) => void (f.caFileName = name));
    } catch {
      setError(t('editor.error.import'));
    }
  };

  return (
    <Sheet
      title={t(profile ? 'editor.titleEdit' : 'editor.titleNew')}
      leading={{ title: t('editor.cancel'), onPress: onClose, testID: 'editor-cancel' }}
      trailing={{ title: t('editor.save'), onPress: save, disabled: saving, bold: true, testID: 'editor-save' }}
      onDismiss={onClose}
      testID="account-editor"
    >
      <FormSection>
        <Field
          label={t('editor.user')}
          value={form.user}
          onChange={(v) => change((f) => void (f.user = v))}
          editable={profile === null}
          colors={colors}
          testID="editor-user"
        />
        <Field
          label={t('editor.password')}
          value={form.password}
          onChange={(v) => change((f) => void (f.password = v))}
          secure
          colors={colors}
          testID="editor-password"
        />
        <Field label={t('editor.domain')} value={form.domain} onChange={(v) => change((f) => void (f.domain = v))} colors={colors} testID="editor-domain" />
        <Field
          label={t('editor.profileName')}
          value={form.profileName}
          onChange={(v) => change((f) => void (f.profileName = v))}
          colors={colors}
          last
          testID="editor-profile-name"
        />
      </FormSection>
      <FormSection>
        <View style={[styles.row, styles.separated, { borderBottomColor: colors.separator }]}>
          <Text style={[styles.label, { color: colors.text }]}>{t('editor.transport')}</Text>
          <View style={[styles.segments, { backgroundColor: colors.fill }]} accessibilityRole="radiogroup">
            {TRANSPORTS.map((transport) => {
              const selected = form.transport === transport;
              return (
                <Pressable
                  key={transport}
                  onPress={() => change((f) => f.setTransport(transport))}
                  accessibilityRole="radio"
                  aria-checked={selected}
                  style={[styles.segment, selected && { backgroundColor: colors.background }]}
                  testID={`editor-transport-${transport}`}
                >
                  <Text style={[styles.segmentText, { color: colors.text }, selected && styles.bold]}>{transport.toUpperCase()}</Text>
                </Pressable>
              );
            })}
          </View>
        </View>
        <Field
          label={t('editor.port')}
          value={form.portText}
          onChange={(v) => change((f) => void (f.portText = v))}
          numeric
          colors={colors}
          testID="editor-port"
        />
        {form.showsUDPWarning ? (
          <View style={[styles.row, styles.separated, { borderBottomColor: colors.separator }]} testID="editor-udp-warning">
            <Ionicons name="warning-outline" size={18} color={colors.orange} />
            <Text style={[styles.label, styles.fill, { color: colors.orange }]}>{t('editor.udpWarning')}</Text>
          </View>
        ) : null}
        <View style={styles.row}>
          <Text style={[styles.label, styles.fill, { color: colors.text }]}>{t('editor.registers')}</Text>
          <Switch
            value={form.registers}
            onValueChange={(on) => change((f) => void (f.registers = on))}
            accessibilityLabel={t('editor.registers')}
            testID="editor-registers"
          />
        </View>
      </FormSection>
      <FormSection header={t('editor.ca')}>
        <View style={styles.row}>
          <Text style={[styles.label, styles.fill, { color: colors.text }]} numberOfLines={1} testID="editor-ca-name">
            {form.caFileName ?? ''}
          </Text>
          <Pressable onPress={() => void chooseCA()} accessibilityRole="button" testID="editor-import-ca">
            <Text style={[styles.label, { color: colors.accent }]}>{t('editor.importCA')}</Text>
          </Pressable>
        </View>
      </FormSection>
      {error ? (
        <FormSection>
          <Text style={[styles.label, styles.error, { color: colors.red }]} testID="editor-error">
            {error}
          </Text>
        </FormSection>
      ) : null}
    </Sheet>
  );
}

function Field(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  colors: Colors;
  editable?: boolean;
  secure?: boolean;
  numeric?: boolean;
  last?: boolean;
  testID: string;
}) {
  const { colors } = props;
  const editable = props.editable ?? true;
  return (
    <View style={[styles.row, !props.last && [styles.separated, { borderBottomColor: colors.separator }]]}>
      <TextInput
        value={props.value}
        onChangeText={props.onChange}
        placeholder={props.label}
        placeholderTextColor={colors.placeholder}
        editable={editable}
        secureTextEntry={props.secure}
        keyboardType={props.numeric ? 'number-pad' : 'default'}
        autoCapitalize="none"
        autoCorrect={false}
        accessibilityLabel={props.label}
        style={[styles.input, { color: editable ? colors.text : colors.secondary }]}
        testID={props.testID}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  row: { flexDirection: 'row', alignItems: 'center', gap: 10, paddingHorizontal: 16, minHeight: 44, paddingVertical: 6 },
  separated: { borderBottomWidth: StyleSheet.hairlineWidth },
  label: { fontSize: 17 },
  input: { flex: 1, fontSize: 17, paddingVertical: 6 },
  segments: { flexDirection: 'row', borderRadius: 8, padding: 2, marginLeft: 'auto' },
  segment: { paddingHorizontal: 12, paddingVertical: 5, borderRadius: 7 },
  segmentText: { fontSize: 13 },
  bold: { fontWeight: '600' },
  error: { paddingHorizontal: 16, paddingVertical: 12 },
});
