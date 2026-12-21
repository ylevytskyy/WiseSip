import { useRef, useState, type ComponentRef } from 'react';
import { View } from 'react-native';
import { AppText, Avatar, Card, PressableScale } from '../../design/components';
import { Icon } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { radius, spacing, typography } from '../../design/tokens';
import { Peer } from '../../model/peer';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';
import { AccountMenu } from '../menu/AccountMenu';
import type { AccountView, Actions, RegistrationState, ViewState } from '../state';

/** Swift RegistrationBadge: a coloured dot and word in a tinted capsule. */
export function RegistrationBadge({ state }: { state: RegistrationState }) {
  const theme = useTheme();
  const [text, color] =
    state.kind === 'registered' ? [t('registrationOnline'), theme.green]
    : state.kind === 'registering' ? [t('registrationConnecting'), theme.amber]
    : state.kind === 'failed' ? [t('registrationFailed'), theme.red]
    : [t('registrationOffline'), theme.gray];
  return (
    <View
      style={{
        flexDirection: 'row', alignItems: 'center', gap: 5, alignSelf: 'center', paddingHorizontal: spacing.sm, paddingVertical: spacing.xxs,
        borderRadius: 999, backgroundColor: withOpacity(color, 0.13),
      }}
    >
      <View
        style={{ width: 7, height: 7, borderRadius: 3.5, backgroundColor: color, boxShadow: '0 0 3px ' + withOpacity(color, 0.8) } as object}
      />
      <AppText size={11} weight="semibold" color={color} lines={1}>{text}</AppText>
    </View>
  );
}

/** The "..." button of the account card: it opens the menu (registration lines, Manage Accounts, Appearance, Language, Unregister) below itself. */
function MenuButton({ accounts, onManageAccounts, onUnregister }: { accounts: AccountView[]; onManageAccounts: () => void; onUnregister: () => void }) {
  const theme = useTheme();
  const narrow = useNarrow();
  const box = useRef<ComponentRef<typeof View>>(null);
  const [anchor, setAnchor] = useState<{ x: number; y: number; height: number } | null>(null);
  return (
    <View ref={box} collapsable={false}>
      {/* The 15 pt glyph is far under 44 pt: on a phone the tap counts around it (the drawing stays). */}
      <PressableScale label={t('accountMenuLabel')} hitSlop={narrow ? 15 : undefined} onPress={() => box.current?.measureInWindow((x, y, _w, height) => setAnchor({ x, y, height }))}>
        <Icon name="ellipsis.circle" size={15} color={theme.primary} />
      </PressableScale>
      {anchor ? <AccountMenu anchor={anchor} accounts={accounts} onClose={() => setAnchor(null)} onManageAccounts={onManageAccounts} onUnregister={onUnregister} /> : null}
    </View>
  );
}

/** Swift AccountChip: every switched-on account with its registration.  */
export function AccountCard({ state, actions }: { state: ViewState; actions: Actions }) {
  const accounts = state.accounts;
  return (
    <Card radius={radius.lg} style={{ paddingHorizontal: 9, paddingTop: 9, paddingBottom: 10, gap: spacing.sm }}>
      <View style={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', marginBottom: -1 }}>
        <AppText size={11} weight="semibold" tone="secondary">{t('accountsTitle')}</AppText>
        <MenuButton accounts={accounts} onManageAccounts={actions.openAccountEditor} onUnregister={actions.unregister} />
      </View>
      {accounts.map((a) => (
        <View key={a.id} style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.sm }}>
          <Avatar peer={new Peer(a.user)} size={30} />
          <View style={{ flex: 1, gap: 1 }}>
            <AppText size={13} weight="semibold" lines={1}>{a.label}</AppText>
            <AppText {...typography.caption} tone="secondary" lines={1}>{a.subtitle}</AppText>
          </View>
          <RegistrationBadge state={a.registration} />
        </View>
      ))}
    </Card>
  );
}
