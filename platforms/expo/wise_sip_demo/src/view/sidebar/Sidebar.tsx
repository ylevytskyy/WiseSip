import { ScrollView, View } from 'react-native';
import { AppText, BrandMark } from '../../design/components';
import { useTheme } from '../../design/theme';
import { spacing, titleBarInset, typography } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { useNarrow } from '../layout/NarrowShell';
import { isCallIdle, type Actions, type ViewState } from '../state';
import { AccountCard, RegistrationBadge } from './AccountCard';
import { Dialer } from './Dialer';
import { Recents } from './Recents';
import { SignInCard } from './SignInCard';
import { SourceSwitch } from './SourceSwitch';

/** Swift SidebarView: brand row, the accounts, the media source, the dialer and the recents (signed-in column). */
export function Sidebar({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  // The room for the traffic lights is only there in the three-pane window; a panel starts under the stage's buttons.
  const narrow = useNarrow();
  const signedIn = (
    <>
      <AccountCard state={state} actions={actions} />
      <SourceSwitch
        synthetic={state.dialer.syntheticSource}
        enabled={state.dialer.canChangeSource && isCallIdle(state.call)}
        onSelect={actions.setSyntheticSource}
      />
      <Dialer state={state} actions={actions} />
      <Recents recents={state.recents} canRedial={isCallIdle(state.call)} onRedial={actions.redial} />
    </>
  );
  return (
    <View
      testID="sidebar"
      style={{ flex: 1, backgroundColor: theme.panel, paddingHorizontal: spacing.lg, paddingTop: narrow ? 14 : titleBarInset, paddingBottom: 14, gap: 14 }}
    >
      <View style={{ flexDirection: 'row', alignItems: 'center', gap: 9, height: 26 }}>
        <BrandMark size={26} />
        <AppText {...typography.title}>WiseSip</AppText>
        <View style={{ flex: 1 }} />
        <RegistrationBadge state={state.registration} />
      </View>
      {state.isRegistered ? (
        // On a phone the column is taller than the panel (landscape, the keyboard): it scrolls and the keyboard lifts its end.
        narrow ? (
          <ScrollView keyboardShouldPersistTaps="handled" automaticallyAdjustKeyboardInsets contentContainerStyle={{ gap: 14 }}>
            {signedIn}
          </ScrollView>
        ) : signedIn
      ) : (
        <ScrollView keyboardShouldPersistTaps="handled" automaticallyAdjustKeyboardInsets={narrow} contentContainerStyle={{ gap: 14 }}>
          <SignInCard signIn={state.signIn} actions={actions} />
          <AppText {...typography.caption} tone="tertiary">{t('sidebarFooterNote')}</AppText>
        </ScrollView>
      )}
    </View>
  );
}
