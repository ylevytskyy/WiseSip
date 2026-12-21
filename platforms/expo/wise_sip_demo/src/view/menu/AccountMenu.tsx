import { useEffect, useState, type ReactNode } from 'react';
import { Dimensions, Modal, Platform, Pressable, View, type ViewStyle } from 'react-native';
import { AppText } from '../../design/components';
import { Icon } from '../../design/icons';
import { useTheme } from '../../design/theme';
import { appLanguages, themeModes } from '../../kit/settings';
import { t, type L10nKey } from '../../l10n/strings';
import type { AccountView } from '../state';
import { useSettings } from '../settings';

const WIDTH = 224;
const ROW = 24;

/** The role names a menu has on the web (aria); React Native's own list lacks the radio one. */
const role = (name: string) => ({ accessibilityRole: name }) as object;

interface RowProps {
  title: string;
  role: 'menuitem' | 'menuitemradio';
  checked?: boolean;
  submenu?: boolean;
  back?: boolean;
  open?: boolean;
  onPress: () => void;
  onHover?: () => void;
  onLayoutY?: (y: number) => void;
}

/** "1001@host: Registered at 07:05:13 for 59 min" for each registered account (Swift AccountChip menu Text). */
function registeredLines(accounts: AccountView[]): { id: string; text: string }[] {
  return accounts.flatMap((a) =>
    a.registration.kind === 'registered' && a.registeredAt
      ? [{ id: a.id, text: a.label + ': ' + t('accountRegisteredStatus', a.registeredAt, Math.floor(a.registration.expires / 60)) }]
      : []);
}

/** A line a menu only tells: greyed, not a button (a disabled macOS menu item). */
function InfoLine({ text }: { text: string }) {
  const theme = useTheme();
  return (
    <View style={{ minHeight: ROW, paddingVertical: 3, paddingRight: 6, paddingLeft: 24, justifyContent: 'center' }}>
      {/* The menu keeps its width: the line wraps where a macOS menu would grow. */}
      <AppText size={13} color={theme.secondary} lines={3}>{text}</AppText>
    </View>
  );
}

/** One row of a macOS context menu: a check column, the title, a chevron for a submenu; under the pointer it takes the accent. */
function Row({ title, role: kind, checked, submenu, back, open, onPress, onHover, onLayoutY }: RowProps) {
  const theme = useTheme();
  const [hover, setHover] = useState(false);
  const lit = hover || open;
  const color = lit ? '#ffffff' : theme.primary;
  return (
    <Pressable
      {...role(kind)}
      accessibilityLabel={title}
      {...(kind === 'menuitemradio' ? { 'aria-checked': !!checked } : submenu ? { 'aria-expanded': !!open } : {})}
      onPress={onPress}
      onHoverIn={() => {
        setHover(true);
        onHover?.();
      }}
      onHoverOut={() => setHover(false)}
      onLayout={(e) => onLayoutY?.(e.nativeEvent.layout.y)}
      style={{ minHeight: ROW, paddingVertical: 3, borderRadius: 5, paddingHorizontal: 6, flexDirection: 'row', alignItems: 'center', gap: 4, backgroundColor: lit ? '#0a62d8' : 'transparent' }}
    >
      <View aria-hidden style={{ width: 14, alignItems: 'center' }}>{checked ? <Icon name="checkmark" size={11} color={color} /> : back ? <Icon name="chevron.left" size={11} color={color} /> : null}</View>
      <AppText size={13} color={color} lines={1} style={{ flex: 1 }}>{title}</AppText>
      {submenu ? <View aria-hidden><Icon name="chevron.right" size={10} color={color} /></View> : null}
    </Pressable>
  );
}

function Panel({ children, style, testID, label }: { children: ReactNode; style?: ViewStyle; testID?: string; label: string }) {
  const theme = useTheme();
  const dark = theme.scheme === 'dark';
  const web = Platform.OS === 'web';
  return (
    <View
      testID={testID}
      {...role('menu')}
      accessibilityLabel={label}
      style={[
        {
          width: WIDTH, padding: 5, borderRadius: 10, borderWidth: 1, borderColor: dark ? 'rgba(255,255,255,0.16)' : 'rgba(0,0,0,0.12)',
          backgroundColor: dark ? (web ? 'rgba(44,44,46,0.82)' : 'rgb(44,44,46)') : web ? 'rgba(246,246,246,0.86)' : 'rgb(246,246,246)',
          boxShadow: dark ? '0 10px 30px rgba(0,0,0,0.5)' : '0 10px 30px rgba(0,0,0,0.22)',
        } as ViewStyle,
        web ? ({ backdropFilter: 'blur(30px) saturate(1.8)' } as ViewStyle) : null,
        style,
      ]}
    >
      {children}
    </View>
  );
}

const Divider = () => {
  const theme = useTheme();
  return <View style={{ height: 1, marginVertical: 4, marginHorizontal: 6, backgroundColor: theme.hairline }} />;
};

type Sub = 'appearance' | 'language' | null;

/**
 * The menu of the sidebar's "..." button (Swift CallCommands: Manage Accounts, the Appearance and Language pickers). It opens
 * at `anchor` (window coordinates of the button); on the web it looks like a macOS context menu, elsewhere it is the same
 * rows drawn in a platform modal. A submenu opens beside the row on hover or press.
 */
export function AccountMenu({ anchor, accounts, onClose, onManageAccounts, onUnregister }: {
  anchor: { x: number; y: number; height: number };
  accounts: AccountView[];
  onClose: () => void;
  onManageAccounts: () => void;
  onUnregister: () => void;
}) {
  const settings = useSettings();
  const [sub, setSub] = useState<Sub>(null);
  const [rowTops, setRowTops] = useState<Partial<Record<'appearance' | 'language', number>>>({});
  const rowTop = (row: 'appearance' | 'language') => (y: number) => setRowTops((tops) => (tops[row] === y ? tops : { ...tops, [row]: y }));
  const { width: screen } = Dimensions.get('window');
  const left = Math.max(8, Math.min(anchor.x, screen - WIDTH - 8));
  // The flyout goes right of the menu, or left when the window has no room for it.
  const flip = left + WIDTH * 2 > screen;
  // A phone has no room on either side: the submenu replaces the panel's rows instead of flying out.
  const inline = screen < 2 * WIDTH + 16;
  const choose = (done: () => void) => () => {
    done();
    onClose();
  };

  useEffect(() => {
    if (Platform.OS !== 'web') return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const appearanceKey: Record<(typeof themeModes)[number], L10nKey> = { system: 'appearanceSystem', light: 'appearanceLight', dark: 'appearanceDark' };
  const items = sub === 'appearance'
    ? themeModes.map((mode) => ({ id: mode, title: t(appearanceKey[mode]), checked: settings.theme === mode, pick: () => settings.setTheme(mode) }))
    : appLanguages.map((l) => ({ id: l.id, title: l.title ?? t('languageSystem'), checked: settings.language === l.id, pick: () => settings.setLanguage(l.id) }));

  return (
    <Modal transparent animationType="none" visible onRequestClose={onClose} supportedOrientations={['portrait', 'landscape']}>
      <Pressable accessibilityLabel="" style={{ flex: 1 }} onPress={onClose}>
        <View pointerEvents="box-none" style={{ position: 'absolute', left, top: anchor.y + anchor.height + 4 }}>
          <Pressable>
            <Panel testID="account-menu" label={t('accountMenuLabel')}>
              {sub && inline ? (
                <>
                  <Row title={t(sub === 'appearance' ? 'menuAppearance' : 'menuLanguage')} role="menuitem" back onPress={() => setSub(null)} />
                  <Divider />
                  {items.map((item) => (
                    <Row key={item.id} title={item.title} role="menuitemradio" checked={item.checked} onPress={choose(item.pick)} />
                  ))}
                </>
              ) : (
                <>
                  {registeredLines(accounts).map((line) => <InfoLine key={line.id} text={line.text} />)}
                  {registeredLines(accounts).length > 0 ? <Divider /> : null}
                  <Row title={t('menuManageAccounts')} role="menuitem" onHover={() => setSub(null)} onPress={choose(onManageAccounts)} />
                  <Divider />
                  <Row
                    title={t('menuAppearance')} role="menuitem" submenu open={sub === 'appearance'}
                    onLayoutY={rowTop('appearance')}
                    onHover={() => setSub('appearance')} onPress={() => setSub('appearance')}
                  />
                  <Row
                    title={t('menuLanguage')} role="menuitem" submenu open={sub === 'language'}
                    onLayoutY={rowTop('language')}
                    onHover={() => setSub('language')} onPress={() => setSub('language')}
                  />
                  <Divider />
                  <Row title={t('accountUnregisterAction')} role="menuitem" onHover={() => setSub(null)} onPress={choose(onUnregister)} />
                </>
              )}
            </Panel>
            {sub && !inline ? (
              <Panel
                testID="account-submenu"
                label={t(sub === 'appearance' ? 'menuAppearance' : 'menuLanguage')}
                style={{ position: 'absolute', top: (rowTops[sub] ?? 0), ...(flip ? { right: WIDTH - 2 } : { left: WIDTH - 2 }) }}
              >
                {items.map((item) => (
                  <Row key={item.id} title={item.title} role="menuitemradio" checked={item.checked} onPress={choose(item.pick)} />
                ))}
              </Panel>
            ) : null}
          </Pressable>
        </View>
      </Pressable>
    </Modal>
  );
}
