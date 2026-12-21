import { useState } from 'react';
import { Keyboard, TextInput, View } from 'react-native';
import { AppText, Card, Keypad, PressableScale } from '../../design/components';
import { Icon } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { font, radius, spacing, typography } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';
import { useKeyboardUp } from '../layout/useKeyboardUp';
import { isCallActive, type Actions, type ViewState } from '../state';

function CallButton({ title, symbol, filled, onPress }: { title: string; symbol: 'video.fill' | 'phone.fill'; filled: boolean; onPress?: () => void }) {
  const theme = useTheme();
  const color = filled ? 'white' : theme.green;
  return (
    <PressableScale
      onPress={onPress}
      style={{
        flex: 1, height: 36, borderRadius: 18, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 6,
        backgroundColor: filled ? theme.green : withOpacity(theme.green, 0.16),
      }}
    >
      <Icon name={symbol} size={10} color={color} weight="semibold" />
      <AppText size={13} weight="semibold" color={color}>{title}</AppText>
    </PressableScale>
  );
}

/** Swift DialerView: the account to call from, the number line, the keypad and the video and audio buttons. */
export function Dialer({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  const narrow = useNarrow();
  // The software keyboard covers the keypad and the call buttons: while it is up the keypad steps aside.
  const keyboardUp = useKeyboardUp();
  const d = state.dialer;
  const inCall = isCallActive(state.call);
  const from = state.accounts.find((a) => a.id === d.fromAccountId) ?? state.accounts[0];
  const canCall = d.canCall && d.target.trim() !== '';
  const big = inCall ? d.sentDigits !== '' : d.target !== '';
  const [picking, setPicking] = useState(false);
  // The list closes for good when fewer than two accounts are left (adjusted while rendering, not in an effect).
  if (picking && state.accounts.length < 2) setPicking(false);
  const line = d.sentDigits !== '' ? d.sentDigits : t('dialerKeysSendTones');
  return (
    <Card radius={radius.lg} style={{ paddingVertical: spacing.md - 1, paddingHorizontal: 9, gap: spacing.md }}>
      {state.accounts.length >= 2 ? (
        <View style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.sm, paddingHorizontal: 0 }}>
          <AppText {...typography.caption} tone="secondary">{t('dialerFromAccount')}</AppText>
          <PressableScale
            label={t('dialerFromAccount')}
            expanded={picking}
            onPress={() => setPicking((open) => !open)}
            style={{
              flex: 1, minHeight: 20, borderRadius: 5, backgroundColor: 'rgb(87,88,94)', flexDirection: 'row', alignItems: 'center',
              paddingLeft: 8, paddingRight: 4, paddingBottom: 2,
            }}
          >
            <AppText size={13} weight="semibold" style={{ flex: 1, color: 'white' }} lines={1}>{from?.label}</AppText>
            <Icon name="chevron.up.chevron.down" size={11} color={theme.primary} weight="semibold" />
          </PressableScale>
        </View>
      ) : null}
      {picking && state.accounts.length >= 2 ? (
        <View testID="dial-from-list" style={{ borderRadius: radius.sm, backgroundColor: theme.controlFill, borderWidth: 1, borderColor: theme.hairline, paddingVertical: 4 }}>
          {state.accounts.map((a) => (
            <PressableScale
              key={a.id}
              label={a.label}
              onPress={() => {
                setPicking(false);
                actions.setDialFrom(a.id);
              }}
              style={{ flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 8, paddingVertical: 5 }}
            >
              <View style={{ width: 12 }}>{a.id === from?.id ? <Icon name="checkmark" size={11} color={theme.primary} weight="semibold" /> : null}</View>
              <AppText size={13} weight="medium" lines={1} style={{ flex: 1 }}>{a.label}</AppText>
            </PressableScale>
          ))}
        </View>
      ) : null}
      <View style={{ height: 34, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: spacing.xs }}>
        {inCall ? (
          <AppText size={big ? 22 : 16} weight="medium" rounded tone={big ? 'primary' : 'secondary'} lines={1} align="center">
            {line}
          </AppText>
        ) : (
          // Swift TextField: letters and SIP addresses too; Return places a video call.
          <TextInput
            accessibilityLabel={t('dialerTargetPlaceholder')}
            value={d.target}
            onChangeText={(text) => actions.setTarget(text)}
            onSubmitEditing={() => actions.call(true)}
            placeholder={t('dialerTargetPlaceholder')}
            placeholderTextColor={theme.tertiary}
            returnKeyType="go"
            keyboardType="email-address"
            autoCapitalize="none"
            autoCorrect={false}
            maxFontSizeMultiplier={1.3}
            style={[font({ size: big ? 22 : 13, weight: 'medium', rounded: true }), { flex: 1, minWidth: 0, textAlign: 'center', color: theme.primary, padding: 0, outlineStyle: 'none' } as object]}
          />
        )}
        {!inCall && d.target !== '' ? (
          <PressableScale onPress={() => actions.backspace()}>
            <Icon name="delete.left.fill" size={14} color={theme.secondary} />
          </PressableScale>
        ) : null}
      </View>
      {/* A key goes to the end of the number, as Swift's += does; the phone's keyboard steps aside so the call buttons show. */}
      {narrow && keyboardUp ? null : (
        <Keypad
          keySize={52}
          onKey={(key) => {
            Keyboard.dismiss();
            actions.typeKey(key);
          }}
        />
      )}
      <View style={{ flexDirection: 'row', gap: 10, opacity: canCall ? 1 : 0.45 }} pointerEvents={canCall ? 'auto' : 'none'}>
        <CallButton title={t('dialerVideo')} symbol="video.fill" filled onPress={() => actions.call(true)} />
        <CallButton title={t('dialerAudio')} symbol="phone.fill" filled={false} onPress={() => actions.call(false)} />
      </View>
    </Card>
  );
}
