import { Pressable, TextInput, View } from 'react-native';
import { AppText, Card, Field, PressableScale, PrimaryButton, SecondaryButton } from '../../design/components';
import { Icon } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { font, radius, spacing, typography } from '../../design/tokens';
import { t } from '../../l10n/strings';
import type { Actions, SignInFields, SignInView } from '../state';

/** A text field of the form. */
function Input({ label, value, onChange, onSubmit, secure, digits, disabled }: {
  label: string; value: string; onChange: (text: string) => void; onSubmit?: () => void; secure?: boolean; digits?: boolean; disabled: boolean;
}) {
  const theme = useTheme();
  return (
    <TextInput
      accessibilityLabel={label}
      value={value}
      onChangeText={onChange}
      onSubmitEditing={onSubmit}
      returnKeyType={onSubmit ? 'go' : 'next'}
      placeholder={label}
      placeholderTextColor={theme.tertiary}
      secureTextEntry={secure}
      keyboardType={digits ? 'number-pad' : 'default'}
      editable={!disabled}
      autoCapitalize="none"
      autoCorrect={false}
      maxFontSizeMultiplier={1.3}
      style={[font({ size: 13, digits }), { flex: 1, color: theme.primary, paddingVertical: 6, paddingHorizontal: 0, outlineStyle: 'none' } as object]}
    />
  );
}

/** Two buttons, UDP and TCP (Swift's segmented picker). */
function TransportPicker({ tcp, disabled, onChange }: { tcp: boolean; disabled: boolean; onChange: (tcp: boolean) => void }) {
  const theme = useTheme();
  return (
    <View accessibilityRole="radiogroup" accessibilityLabel={t('signInTransport')} style={{ flexDirection: 'row', padding: 1, borderRadius: 6, backgroundColor: theme.input, borderWidth: 1, borderColor: theme.hairline }}>
      {[false, true].map((value) => (
        <Pressable
          key={String(value)}
          accessibilityRole="radio"
          accessibilityLabel={value ? 'TCP' : 'UDP'}
          accessibilityState={{ selected: value === tcp, disabled }}
          disabled={disabled}
          onPress={() => onChange(value)}
          style={{ flex: 1, height: 26, borderRadius: 5, alignItems: 'center', justifyContent: 'center', backgroundColor: value === tcp ? withOpacity(theme.primary, 0.3) : 'transparent' }}
        >
          <AppText size={13} weight="semibold">{value ? 'TCP' : 'UDP'}</AppText>
        </Pressable>
      ))}
    </View>
  );
}

/** Swift SignInCard: the account form, shown in the sidebar until the phone is registered. */
export function SignInCard({ signIn, actions }: { signIn: SignInView; actions: Actions }) {
  const theme = useTheme();
  const busy = signIn.busy;
  const set = (fields: SignInFields) => actions.setSignIn(fields);
  // Swift submit(): Return in Server or Port registers when the form can.
  const submit = () => {
    if (signIn.canRegister && !busy) actions.register();
  };
  return (
    <Card radius={radius.lg} style={{ padding: 14, gap: 10 }}>
      <AppText {...typography.headline}>{t('signInTitle')}</AppText>
      <AppText {...typography.caption} tone="secondary">{t('signInSubtitle')}</AppText>
      {signIn.noneOn ? <AppText {...typography.caption} tone="secondary">{t('accountsNoneOn')}</AppText> : null}
      {signIn.profiles.length > 1 ? (
        <View style={{ flexDirection: 'row', flexWrap: 'wrap', gap: spacing.xs }}>
          {signIn.profiles.map((p) => {
            const selected = p.id === signIn.selectedProfileId;
            return (
              <PressableScale
                key={p.id}
                label={p.label}
                disabled={busy}
                onPress={() => actions.selectSignInProfile(p.id)}
                style={{
                  paddingHorizontal: spacing.sm, paddingVertical: spacing.xxs + 1, borderRadius: 999, borderWidth: 1,
                  borderColor: selected ? withOpacity(theme.violet, 0.45) : theme.hairline, backgroundColor: selected ? theme.cardHover : theme.controlFill,
                }}
              >
                <AppText size={12} weight={selected ? 'semibold' : 'regular'} lines={1}>{p.label}</AppText>
              </PressableScale>
            );
          })}
        </View>
      ) : null}
      <Field symbol="person.fill">
        <Input label={t('signInUserPlaceholder')} value={signIn.user} onChange={(user) => set({ user })} disabled={busy} />
      </Field>
      <Field symbol="key.fill">
        <Input secure label={t('signInPasswordPlaceholder')} value={signIn.password} onChange={(password) => set({ password })} disabled={busy} />
      </Field>
      <View style={{ flexDirection: 'row', gap: spacing.sm }}>
        <View style={{ flex: 1 }}>
          <Field symbol="server.rack">
            <Input label={t('signInServerPlaceholder')} value={signIn.server} onChange={(server) => set({ server })} onSubmit={submit} disabled={busy} />
          </Field>
        </View>
        <View style={{ width: 72 }}>
          <Field>
            <Input digits label={t('signInPortPlaceholder')} value={signIn.portText} onChange={(portText) => set({ portText })} onSubmit={submit} disabled={busy} />
          </Field>
        </View>
      </View>
      <TransportPicker tcp={signIn.tcp} disabled={busy} onChange={(tcp) => set({ tcp })} />
      {signIn.failure ? (
        <View style={{ flexDirection: 'row', alignItems: 'flex-start', gap: spacing.xs }}>
          <View style={{ paddingTop: 1 }}><Icon name="exclamationmark.triangle.fill" size={11} color={theme.red} /></View>
          <View style={{ flex: 1 }}><AppText {...typography.caption} color={theme.red}>{signIn.failure}</AppText></View>
        </View>
      ) : null}
      {busy ? (
        <SecondaryButton title={t('signInConnectingCancel')} onPress={() => actions.cancelRegister()} />
      ) : (
        <PrimaryButton title={t('signInRegister')} disabled={!signIn.canRegister} onPress={() => actions.register()} />
      )}
      <SecondaryButton title={t('accountManageAction')} symbol="person.2.fill" onPress={() => actions.openAccountEditor()} />
    </Card>
  );
}
