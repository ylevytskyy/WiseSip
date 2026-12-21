// Accounts and the appearance (Swift SettingsView.swift). Logic lives in `AccountForm` and `AccountService`. New: a
// failed account says why under its status word (the Swift row shows the word only).
import Ionicons from '@expo/vector-icons/Ionicons';
import { useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Switch, Text, View } from 'react-native';

import type { Appearance } from '../../kit/accountForm';
import type { AccountProfile } from '../../kit/models';
import { t } from '../../l10n/strings';
import { useModel } from '../modelContext';
import { type Colors, useTheme } from '../theme';
import AccountEditor from './AccountEditor';
import { statusReasonText, statusWord } from './texts';

const APPEARANCES: Appearance[] = ['system', 'light', 'dark'];

/** Which editor is open: a new account, or the stored profile of a user. */
type Editing = { kind: 'new' } | { kind: 'edit'; profile: AccountProfile } | null;

const errorText = (error: unknown): string => (error instanceof Error ? error.message : String(error));

export default function Settings() {
  const model = useModel();
  const { colors } = useTheme();
  const [editing, setEditing] = useState<Editing>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const profiles = [...model.store.profiles()].sort((a, b) => (a.user < b.user ? -1 : a.user > b.user ? 1 : 0));

  const attempt = (action: Promise<void>) => action.catch((error: unknown) => setFailure(errorText(error)));

  return (
    <View style={[styles.fill, { backgroundColor: colors.grouped }]} testID="settings">
      <ScrollView contentContainerStyle={styles.content}>
        <Text style={[styles.title, { color: colors.text }]} accessibilityRole="header">
          {t('tab.settings')}
        </Text>
        <Text style={[styles.header, { color: colors.secondary }]}>{t('settings.accounts')}</Text>
        <View style={[styles.group, { backgroundColor: colors.background }]}>
          {profiles.map((profile) => (
            <AccountRow
              key={profile.user}
              profile={profile}
              colors={colors}
              onEdit={() => setEditing({ kind: 'edit', profile })}
              onRegisters={(on) => void attempt(model.accounts.setRegisters(on, profile.user))}
              onRemove={() => void attempt(model.accounts.remove(profile.user))}
            />
          ))}
          <Pressable
            onPress={() => setEditing({ kind: 'new' })}
            accessibilityRole="button"
            style={styles.addRow}
            testID="settings-add-account"
          >
            <Ionicons name="add" size={22} color={colors.accent} />
            <Text style={[styles.body, { color: colors.accent }]}>{t('settings.addAccount')}</Text>
          </Pressable>
        </View>
        <Text style={[styles.header, { color: colors.secondary }]}>{t('settings.appearance')}</Text>
        <View style={[styles.group, styles.appearanceRow, { backgroundColor: colors.background }]}>
          <Text style={[styles.body, { color: colors.text }]}>{t('settings.appearance')}</Text>
          <View style={[styles.segments, { backgroundColor: colors.fill }]} accessibilityRole="radiogroup">
            {APPEARANCES.map((appearance) => {
              const selected = model.appearance === appearance;
              return (
                <Pressable
                  key={appearance}
                  onPress={() => void model.setAppearance(appearance)}
                  accessibilityRole="radio"
                  aria-checked={selected}
                  style={[styles.segment, selected && { backgroundColor: colors.background }]}
                  testID={`appearance-${appearance}`}
                >
                  <Text style={[styles.segmentText, { color: colors.text }, selected && styles.bold]}>
                    {t(`settings.appearance.${appearance}`)}
                  </Text>
                </Pressable>
              );
            })}
          </View>
        </View>
        {failure ? (
          <View style={[styles.group, styles.failure, { backgroundColor: colors.background }]}>
            <Text style={[styles.body, { color: colors.red }]} testID="settings-failure">
              {failure}
            </Text>
          </View>
        ) : null}
      </ScrollView>
      {editing ? (
        <AccountEditor profile={editing.kind === 'edit' ? editing.profile : null} onClose={() => setEditing(null)} />
      ) : null}
    </View>
  );
}

function AccountRow(props: {
  profile: AccountProfile;
  colors: Colors;
  onEdit: () => void;
  onRegisters: (on: boolean) => void;
  onRemove: () => void;
}) {
  const model = useModel();
  const { profile, colors } = props;
  const user = profile.user;
  const status = model.accounts.status(user);
  const reason = statusReasonText(status);
  return (
    <View style={[styles.accountRow, { borderBottomColor: colors.separator }]} testID={`account-row-${user}`}>
      <View style={styles.line}>
        <View style={styles.fill}>
          <Text style={[styles.accountName, { color: colors.text }]} numberOfLines={1}>
            {profile.profileName === '' ? user : profile.profileName}
          </Text>
          <Text style={[styles.caption, { color: colors.secondary }]} numberOfLines={1} testID="account-address">
            {`${user}@${profile.domain}:${profile.port} · ${profile.transportRaw.toUpperCase()}`}
          </Text>
        </View>
        <Text style={[styles.caption, { color: colors.secondary }]} testID="account-status">
          {statusWord(status)}
        </Text>
      </View>
      {reason !== null ? (
        <Text style={[styles.caption, { color: colors.red }]} testID="account-status-reason">
          {reason}
        </Text>
      ) : null}
      {model.accounts.notice(user) === 'newIdentity' ? (
        <View style={styles.line} testID="account-notice">
          <Text style={[styles.caption, styles.fill, { color: colors.orange }]}>{t('settings.notice.newIdentity')}</Text>
          <Pressable onPress={() => model.accounts.dismissNotice(user)} accessibilityRole="button" testID="account-notice-dismiss">
            <Text style={[styles.body, { color: colors.accent }]}>{t('settings.notice.dismiss')}</Text>
          </Pressable>
        </View>
      ) : null}
      <View style={styles.line}>
        <Text style={[styles.body, styles.fill, { color: colors.text }]}>{t('settings.registers')}</Text>
        <Switch
          value={profile.registers}
          onValueChange={props.onRegisters}
          accessibilityLabel={t('settings.registers')}
          testID="account-registers"
        />
        <Pressable onPress={props.onEdit} accessibilityRole="button" testID="account-edit" hitSlop={6}>
          <Text style={[styles.body, { color: colors.accent }]}>{t('settings.edit')}</Text>
        </Pressable>
        <Pressable onPress={props.onRemove} accessibilityRole="button" testID="account-remove" hitSlop={6}>
          <Text style={[styles.body, { color: colors.red }]}>{t('settings.remove')}</Text>
        </Pressable>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  content: { paddingHorizontal: 16, paddingBottom: 30 },
  title: { fontSize: 34, fontWeight: '700', paddingHorizontal: 4, paddingTop: 52, paddingBottom: 6 },
  header: { fontSize: 13, textTransform: 'uppercase', paddingHorizontal: 16, paddingTop: 18, paddingBottom: 6 },
  group: { borderRadius: 12, overflow: 'hidden' },
  accountRow: { paddingHorizontal: 16, paddingVertical: 10, gap: 6, borderBottomWidth: StyleSheet.hairlineWidth },
  line: { flexDirection: 'row', alignItems: 'center', gap: 12 },
  accountName: { fontSize: 17, fontWeight: '600' },
  caption: { fontSize: 12 },
  body: { fontSize: 17 },
  bold: { fontWeight: '600' },
  addRow: { flexDirection: 'row', alignItems: 'center', gap: 8, paddingHorizontal: 16, paddingVertical: 12 },
  appearanceRow: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', paddingHorizontal: 16, paddingVertical: 10, gap: 12 },
  segments: { flexDirection: 'row', borderRadius: 8, padding: 2 },
  segment: { paddingHorizontal: 12, paddingVertical: 5, borderRadius: 7 },
  segmentText: { fontSize: 13 },
  failure: { marginTop: 18, paddingHorizontal: 16, paddingVertical: 12 },
});
