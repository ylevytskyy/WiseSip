import { useEffect, useRef, useState, type ReactNode } from 'react';
import { KeyboardAvoidingView, Platform, Pressable, ScrollView, TextInput, UIManager, View, type ScrollViewInstance } from 'react-native';
import { AppText, PressableScale, PrimaryButton, SecondaryButton, SectionHeader } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { font, radius, spacing, typography } from '../../design/tokens';
import { draftFromProfile, makeDraft, type AccountDraft, type AccountValidationError, type Transport } from '../../kit/accountProfile';
import { t, type L10nKey } from '../../l10n/strings';
import { useInsets } from '../layout/insets';
import { useNarrow } from '../layout/NarrowShell';
import { useKeyboardUp } from '../layout/useKeyboardUp';
import { RegistrationBadge } from '../sidebar/AccountCard';
import { useFlat } from '../stage/surface';
import type { Actions, EditorProfileView, ViewState } from '../state';

/** The sheet of Swift AccountEditorView: 660 by 534 at least 660 by 460. */
export const sheetSize = { width: 660, height: 534 } as const;

const errorKey: Record<AccountValidationError, L10nKey> = {
  emptyUser: 'accountEditorErrorEmptyUser',
  emptyDomain: 'accountEditorErrorEmptyDomain',
  invalidPort: 'accountEditorErrorInvalidPort',
};

/** Swift DSField as the editor draws it: a 31 high well with a faint edge, the symbol in secondary grey, the error under it. */
function Field({ label, symbol, error, children }: { label?: string; symbol?: IconName; error?: string; children: ReactNode }) {
  const theme = useTheme();
  return (
    <View style={{ gap: spacing.xxs }}>
      {label ? <AppText size={10} tone="secondary" style={{ lineHeight: 12 }}>{label}</AppText> : null}
      <View
        style={{
          flexDirection: 'row', alignItems: 'center', gap: spacing.xs, paddingHorizontal: spacing.sm - 1, height: 31, backgroundColor: theme.input,
          borderRadius: radius.sm, borderWidth: 1, borderColor: error ? theme.red : withOpacity(theme.primary, 0.05),
        }}
      >
        {symbol ? (
          <View style={{ width: 14, alignItems: 'center' }}>
            <Icon name={symbol} size={12} color={theme.tertiary} />
          </View>
        ) : null}
        {children}
      </View>
      {error ? <AppText {...typography.caption} color={theme.red}>{error}</AppText> : null}
    </View>
  );
}

/** A text field of the form: the input inside a Field. */
function Input({ value, onChange, placeholder, secure, digits, label, disabled, onFocus }: {
  value: string; onChange: (text: string) => void; placeholder: string; secure?: boolean; digits?: boolean; label: string; disabled?: boolean;
  onFocus?: (target: number) => void;
}) {
  const theme = useTheme();
  return (
    <TextInput
      testID={secure ? 'editor-password' : undefined}
      accessibilityLabel={label}
      value={value}
      onChangeText={onChange}
      onFocus={(e) => onFocus?.(e.target as number)}
      placeholder={placeholder}
      placeholderTextColor={theme.tertiary}
      secureTextEntry={secure}
      editable={!disabled}
      autoCapitalize="none"
      autoCorrect={false}
      maxFontSizeMultiplier={1.3}
      style={[font({ size: 12.5, weight: value === '' ? 'regular' : 'semibold', digits }), { flex: 1, color: theme.stageText, paddingVertical: 6, paddingHorizontal: 0, outlineStyle: 'none' } as object]}
    />
  );
}

/** A small macOS-style switch. */
function Switch({ on, disabled, label, onChange }: { on: boolean; disabled: boolean; label: string; onChange: (on: boolean) => void }) {
  const theme = useTheme();
  return (
    <Pressable
      accessibilityRole="switch"
      accessibilityLabel={label}
      accessibilityState={{ checked: on, disabled }}
      disabled={disabled}
      onPress={() => onChange(!on)}
      style={{
        width: 32, height: 19, borderRadius: 9.5, justifyContent: 'center', opacity: disabled ? 0.45 : 1,
        backgroundColor: on ? withOpacity(theme.primary, 0.32) : withOpacity(theme.primary, 0.16),
      }}
    >
      <View style={{ width: 15, height: 15, borderRadius: 7.5, backgroundColor: 'rgba(205,205,208,1)', marginLeft: on ? 15 : 2 }} />
    </Pressable>
  );
}

function Banner({ text, symbol, tint }: { text: string; symbol: IconName; tint: string }) {
  const theme = useTheme();
  return (
    <View
      style={{
        flexDirection: 'row', alignItems: 'flex-start', gap: spacing.sm, padding: spacing.sm, borderRadius: radius.sm,
        backgroundColor: withOpacity(tint, 0.12), borderWidth: 1, borderColor: withOpacity(tint, 0.3),
      }}
    >
      <View style={{ paddingTop: 1 }}><Icon name={symbol} size={13} color={tint} weight="semibold" /></View>
      <View style={{ flex: 1 }}><AppText {...typography.caption} color={theme.primary}>{text}</AppText></View>
    </View>
  );
}

function ProfileRow({ row, selected, onSelect, onSwitch }: { row: EditorProfileView; selected: boolean; onSelect: () => void; onSwitch: (on: boolean) => void }) {
  const theme = useTheme();
  const dot = row.registration.kind === 'registered' ? theme.green : row.registration.kind === 'registering' ? theme.amber : row.registration.kind === 'failed' ? theme.red : theme.hairline;
  return (
    <View
      testID={'editor-row-' + row.profile.user}
      style={{
        flexDirection: 'row', alignItems: 'center', gap: spacing.xs, paddingHorizontal: spacing.sm - 1, paddingVertical: spacing.xs - 1, borderRadius: radius.sm,
        backgroundColor: selected ? theme.cardHover : 'transparent', borderWidth: 1, borderColor: selected ? withOpacity(theme.violet, 0.45) : 'transparent',
      }}
    >
      <Pressable accessibilityRole="button" accessibilityLabel={row.label} onPress={onSelect} style={{ flex: 1, flexDirection: 'row', alignItems: 'center', gap: spacing.sm }}>
        <View style={{ width: 8, height: 8, borderRadius: 4, backgroundColor: dot }} />
        <View style={{ flex: 1, gap: 2, alignItems: 'flex-start' }}>
          <AppText size={13} weight="semibold" lines={1}>{row.label}</AppText>
          <AppText size={11} tone="secondary" lines={1}>{row.subtitle}</AppText>
          {row.on ? <View style={{ alignSelf: 'flex-start', marginTop: 1, marginBottom: 1 }}><RegistrationBadge state={row.registration} /></View> : null}
          {row.busy ? <AppText size={10} color={theme.amber}>{t('accountEditorRegisterBusy')}</AppText> : null}
        </View>
      </Pressable>
      <Switch on={row.on} disabled={!row.canModify} label={t('accountEditorRegisterSwitch')} onChange={onSwitch} />
    </View>
  );
}

function ToolButton({ symbol, label, disabled, onPress }: { symbol: IconName; label: string; disabled?: boolean; onPress: () => void }) {
  const theme = useTheme();
  const narrow = useNarrow();
  return (
    <PressableScale label={label} disabled={disabled} onPress={onPress} style={{ width: narrow ? 44 : 24, height: narrow ? 44 : 22, alignItems: 'center', justifyContent: 'center', opacity: disabled ? 0.35 : 1 }}>
      <Icon name={symbol} size={12} color={theme.secondary} weight="medium" />
    </PressableScale>
  );
}

function Segment({ options, value, onChange, label }: { options: { value: Transport; title: string }[]; value: Transport; onChange: (v: Transport) => void; label: string }) {
  const theme = useTheme();
  const narrow = useNarrow();
  return (
    <View accessibilityRole="radiogroup" accessibilityLabel={label} style={{ flexDirection: 'row', ...(narrow ? { alignSelf: 'stretch' } : { width: 200 }), padding: 1, borderRadius: 6, backgroundColor: theme.input, borderWidth: 1, borderColor: theme.hairline }}>
      {options.map((o) => (
        <Pressable
          key={o.value}
          accessibilityRole="radio"
          accessibilityState={{ selected: o.value === value }}
          onPress={() => onChange(o.value)}
          style={{ flex: 1, height: narrow ? 32 : 18, borderRadius: 5, alignItems: 'center', justifyContent: 'center', backgroundColor: o.value === value ? withOpacity(theme.primary, 0.3) : 'transparent' }}
        >
          <AppText size={13} weight="semibold">{o.title}</AppText>
        </Pressable>
      ))}
    </View>
  );
}

/**
 * The account editor, centred over the window (Swift AccountEditorView as a sheet): the profiles with a register switch each, + and -,
 * the form of the selected one with its errors, Done and Save (& Register). The draft, the selection and the errors are the sheet's.
 */
export function AccountEditor({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  const flat = useFlat();
  const narrow = useNarrow();
  const insets = useInsets();
  const editor = state.accountEditor;
  const rows = editor?.profiles ?? [];
  // onAppear: the form opens on the first profile, else on a new one.
  const [first] = useState(() => rows[0]);
  const [selectedId, setSelectedId] = useState<string | null>(first?.id ?? null);
  const [draft, setDraft] = useState<AccountDraft>(() => (first ? draftFromProfile(first.profile, '') : makeDraft()));
  // On a phone the sheet is one column: the list page, the form pushed on it. An empty list opens on the form.
  const [page, setPage] = useState<'list' | 'form'>(() => (rows.length === 0 ? 'form' : 'list'));
  // The keyboard covers the home indicator: while it is up, the footer does not need its bottom-inset pad.
  const keyboardUp = useKeyboardUp();
  const formRef = useRef<ScrollViewInstance | null>(null);
  const scrollY = useRef(0);
  // A focused field scrolls above the footer's top edge (the KeyboardAvoidingView lifts both over the keyboard).
  // Measure after the keyboard animation settles: on focus the sheet still sits at its full height.
  const reveal = (target: number) => {
    if (!narrow) return;
    setTimeout(() => {
      const scroll = formRef.current;
      if (!scroll) return;
      const lift = (_x: number, y: number, _w: number, h: number) => {
        scroll.measureInWindow((_sx, sy, _sw, sh) => {
          const overBottom = y + h - (sy + sh) + 24;
          const overTop = sy + 8 - y;
          if (overBottom > 0) scroll.scrollTo({ y: scrollY.current + overBottom, animated: true });
          else if (overTop > 0) scroll.scrollTo({ y: Math.max(0, scrollY.current - overTop), animated: true });
        });
      };
      if (typeof target === 'number') UIManager.measureInWindow(target, lift);
      else (target as unknown as ScrollViewInstance).measureInWindow(lift);
    }, 350);
  };
  const [errors, setErrors] = useState<AccountValidationError[]>([]);
  const [pendingDelete, setPendingDelete] = useState<EditorProfileView | null>(null);
  const [saveFailed, setSaveFailed] = useState(false);
  const selection = useRef<string | null>(first?.id ?? null);

  const startNew = () => {
    selection.current = null;
    setSelectedId(null);
    setDraft(makeDraft());
    setErrors([]);
    setSaveFailed(false);
  };
  const select = (row: EditorProfileView) => {
    const id = row.id;
    selection.current = id;
    setSelectedId(id);
    setDraft(draftFromProfile(row.profile, ''));
    setErrors([]);
    setSaveFailed(false);
    void actions.loadPassword(id).then((password) => {
      if (selection.current === id) setDraft((d) => ({ ...d, password }));
    });
  };
  // A tap on a row or on + picks the profile and pushes the form page (narrow only).
  const pick = (row: EditorProfileView) => {
    select(row);
    setPage('form');
  };
  const add = () => {
    startNew();
    setPage('form');
  };
  // onAppear continued: the first profile's saved password arrives after the form has opened.
  useEffect(() => {
    selection.current = first?.id ?? null;
    if (first) {
      const id = first.id;
      void actions.loadPassword(id).then((password) => {
        if (selection.current === id) setDraft((d) => ({ ...d, password }));
      });
    }
    return () => {
      selection.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  if (!editor) return null;
  const draftRow = rows.find((r) => r.id === draft.id);
  const ephemeral = editor.ephemeral;
  const hasCall = draftRow?.busy ?? false;
  const canSave = !ephemeral && (draft.id === null || (draftRow?.canModify ?? true));
  const selectedRow = rows.find((r) => r.id === selectedId);
  const canDelete = !ephemeral && !!selectedRow && selectedRow.canModify;
  const live = !!draftRow?.on;
  const set = (patch: Partial<AccountDraft>) => setDraft((d) => ({ ...d, ...patch }));
  const errorText = (e: AccountValidationError) => (errors.includes(e) ? t(errorKey[e]) : undefined);

  const save = async () => {
    // The switch of the list is the truth: a draft read before it was flipped must not undo it.
    const toSave = draft.id !== null && draftRow ? { ...draft, register: draftRow.on } : draft;
    const result = await actions.saveProfile(toSave);
    if (result.ok) {
      setErrors([]);
      setSaveFailed(false);
      selection.current = result.profile.id;
      setSelectedId(result.profile.id);
      setDraft(draftFromProfile(result.profile, draft.password));
    } else if (result.error.kind === 'invalid') {
      setErrors(result.error.errors);
      setSaveFailed(false);
    } else if (result.error.kind === 'storage') {
      setSaveFailed(true);
    }
  };
  const deleteConfirmed = async (row: EditorProfileView) => {
    setPendingDelete(null);
    await actions.deleteProfile(row.id);
    const next = rows.find((r) => r.id !== row.id);
    if (next) select(next);
    else {
      startNew();
      setPage('form');
    }
  };

  // The in-app capture the pictures come from draws a SwiftUI Divider as a bright rule (white, and a faint white under the list).
  const rule = flat && theme.scheme === 'dark' ? '#ffffff' : theme.hairline;
  const listRule = flat && theme.scheme === 'dark' ? 'rgba(255,255,255,0.18)' : theme.hairline;
  const hairline = { height: 1, backgroundColor: rule } as const;
  const vline = { width: 1, backgroundColor: rule } as const;
  const listRows =
    rows.length === 0 ? (
      <View style={{ flex: 1, alignItems: 'center', justifyContent: 'center', gap: spacing.sm, padding: spacing.lg }}>
        <Icon name="person.crop.circle.badge.plus" size={28} color={theme.tertiary} />
        <AppText {...typography.caption} tone="secondary" align="center">{t('accountEditorEmptyList')}</AppText>
      </View>
    ) : (
      <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: spacing.sm, gap: spacing.xxs }}>
        {rows.map((row) => (
          <ProfileRow key={row.id} row={row} selected={row.id === selectedId} onSelect={() => (narrow ? pick(row) : select(row))} onSwitch={(on) => actions.setRegister(row.id, on)} />
        ))}
      </ScrollView>
    );
  const toolbar = (
    <View style={{ flexDirection: 'row', gap: spacing.xs, paddingHorizontal: spacing.sm, paddingVertical: spacing.xs }}>
      <ToolButton symbol="plus" label={t('accountEditorAddButton')} disabled={ephemeral} onPress={narrow ? add : startNew} />
      <ToolButton symbol="minus" label={t('accountEditorDeleteButton')} disabled={!canDelete} onPress={() => selectedRow && setPendingDelete(selectedRow)} />
    </View>
  );
  const footer = (withSave: boolean) => (
    <View
      style={{
        flexDirection: 'row', alignItems: 'center', paddingHorizontal: spacing.lg, paddingTop: spacing.md,
        paddingBottom: spacing.md + (narrow && !keyboardUp ? insets.bottom : 0), backgroundColor: theme.panel,
      }}
    >
      <SecondaryButton title={t('accountEditorDone')} onPress={actions.closeAccountEditor} />
      <View style={{ flex: 1 }} />
      {withSave ? <PrimaryButton title={t(live && canSave ? 'accountEditorSaveAndRegister' : 'accountEditorSave')} disabled={!canSave} onPress={() => void save()} /> : null}
    </View>
  );
  const confirmOverlay = pendingDelete ? (
    <View testID="delete-confirm" style={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(0,0,0,0.4)' }}>
      <View style={{ width: 300, padding: spacing.lg, gap: spacing.md, borderRadius: radius.md, backgroundColor: theme.panel, borderWidth: 1, borderColor: theme.hairline }}>
        <AppText size={13} weight="bold">{t('accountEditorDeleteConfirmTitle')}</AppText>
        <AppText {...typography.subheadline} tone="secondary">{t('accountEditorDeleteConfirmMessage', pendingDelete.label)}</AppText>
        <View style={{ flexDirection: 'row', justifyContent: 'flex-end', gap: spacing.sm }}>
          <SecondaryButton title={t('accountEditorCancel')} onPress={() => setPendingDelete(null)} />
          <SecondaryButton destructive title={t('accountEditorDeleteConfirmAction')} onPress={() => void deleteConfirmed(pendingDelete)} />
        </View>
      </View>
    </View>
  ) : null;
  const formView = (
    <ScrollView
      ref={formRef}
      style={{ flex: 1, backgroundColor: theme.stage }}
      contentContainerStyle={{ padding: spacing.lg, gap: spacing.lg }}
      pointerEvents={canSave ? 'auto' : 'none'}
      keyboardShouldPersistTaps={narrow ? 'handled' : 'never'}
      onScroll={(e) => (scrollY.current = e.nativeEvent.contentOffset.y)}
      scrollEventThrottle={16}
    >
            <AppText {...typography.headline}>{t(draft.id === null ? 'accountEditorNewAccountTitle' : 'accountEditorEditAccountTitle')}</AppText>
            {ephemeral ? <Banner text={t('accountEditorEphemeralNotice')} symbol="terminal.fill" tint={theme.amber} /> : hasCall ? <Banner text={t('accountEditorActiveCallNotice')} symbol="phone.fill" tint={theme.amber} /> : null}
            {saveFailed ? <Banner text={t('accountSaveFailed')} symbol="exclamationmark.triangle.fill" tint={theme.red} /> : null}
            <View style={{ gap: spacing.sm }}>
              <View style={{ marginBottom: 1 }}><SectionHeader title={t('accountEditorSectionIdentity')} /></View>
              <Field label={t('accountEditorFieldLabel')} symbol="tag.fill">
                <Input label={t('accountEditorFieldLabel')} value={draft.label} onChange={(label) => set({ label })} onFocus={reveal} placeholder={t('accountEditorFieldLabelPlaceholder')} />
              </Field>
              <Field label={t('accountEditorFieldUser')} symbol="person.fill" error={errorText('emptyUser')}>
                <Input label={t('accountEditorFieldUser')} value={draft.user} onChange={(user) => set({ user })} onFocus={reveal} placeholder={t('accountEditorFieldUserPlaceholder')} />
              </Field>
              <Field label={t('accountEditorFieldPassword')} symbol="key.fill">
                <Input secure label={t('accountEditorFieldPassword')} value={draft.password} onChange={(password) => set({ password })} onFocus={reveal} placeholder={t('accountEditorFieldPasswordPlaceholder')} />
              </Field>
            </View>
            <View style={{ gap: spacing.sm }}>
              <View style={{ marginBottom: 1 }}><SectionHeader title={t('accountEditorSectionServer')} /></View>
              <View style={{ flexDirection: 'row', alignItems: 'flex-start', gap: spacing.sm }}>
                <View style={{ flex: 1 }}>
                  <Field label={t('accountEditorFieldDomain')} symbol="server.rack" error={errorText('emptyDomain')}>
                    <Input label={t('accountEditorFieldDomain')} value={draft.domain} onChange={(domain) => set({ domain })} onFocus={reveal} placeholder={t('accountEditorFieldDomainPlaceholder')} />
                  </Field>
                </View>
                <View style={{ width: 110 }}>
                  <Field label={t('accountEditorFieldPort')} error={errorText('invalidPort')}>
                    <Input digits label={t('accountEditorFieldPort')} value={draft.portText} onChange={(portText) => set({ portText })} onFocus={reveal} placeholder={t('accountEditorFieldPortPlaceholder')} />
                  </Field>
                </View>
              </View>
              <View style={{ gap: spacing.xxs }}>
                <AppText {...typography.caption} tone="secondary">{t('accountEditorFieldTransport')}</AppText>
                <Segment
                  label={t('accountEditorFieldTransport')}
                  value={draft.transport}
                  onChange={(transport) => set({ transport })}
                  options={[{ value: 'udp', title: 'UDP' }, { value: 'tcp', title: 'TCP' }]}
                />
              </View>
              <Field label={t('accountEditorFieldOutboundProxy')} symbol="arrow.triangle.branch">
                <Input label={t('accountEditorFieldOutboundProxy')} value={draft.outboundProxyText} onChange={(outboundProxyText) => set({ outboundProxyText })} onFocus={reveal} placeholder={t('accountEditorFieldOutboundProxyPlaceholder')} />
              </Field>
            </View>
    </ScrollView>
  );

  // On a phone the sheet fills the window and the keyboard lifts it; the list is a page, the form is pushed on it.
  if (narrow) {
    return (
      <View testID="account-editor" accessibilityViewIsModal style={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, backgroundColor: theme.stage }}>
        <KeyboardAvoidingView behavior={Platform.OS === 'ios' ? 'padding' : undefined} style={{ flex: 1 }}>
          <View testID="account-editor-sheet" style={{ flex: 1, backgroundColor: theme.stage, overflow: 'hidden' }}>
            {page === 'list' ? (
              <>
                <View
                  style={{
                    flexDirection: 'row', alignItems: 'center', gap: spacing.sm, paddingHorizontal: spacing.lg,
                    paddingTop: spacing.md + insets.top, paddingBottom: spacing.md, backgroundColor: theme.panel,
                  }}
                >
                  <AppText {...typography.title}>{t('accountEditorTitle')}</AppText>
                  <View style={{ flex: 1 }} />
                  <PressableScale label={t('accountEditorDone')} onPress={actions.closeAccountEditor} style={{ width: 44, height: 44, alignItems: 'center', justifyContent: 'center' }}>
                    <Icon name="xmark.circle.fill" size={16} color={theme.secondary} />
                  </PressableScale>
                </View>
                <View style={hairline} />
                <View style={{ flex: 1, backgroundColor: theme.panel }}>{listRows}</View>
                <View style={{ height: 1, backgroundColor: listRule }} />
                {toolbar}
                <View style={hairline} />
                {footer(false)}
              </>
            ) : (
              <>
                <View style={{ paddingTop: insets.top, paddingHorizontal: spacing.sm, backgroundColor: theme.panel }}>
                  <Pressable
                    accessibilityRole="button"
                    accessibilityLabel={t('accountEditorTitle')}
                    onPress={() => setPage('list')}
                    style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.xs, minHeight: 44, paddingHorizontal: spacing.sm }}
                  >
                    <Icon name="chevron.left" size={14} color={theme.primary} weight="semibold" />
                    <AppText {...typography.headline} color={theme.primary}>{t('accountEditorTitle')}</AppText>
                  </Pressable>
                </View>
                <View style={hairline} />
                {formView}
                <View style={hairline} />
                {footer(true)}
              </>
            )}
            {confirmOverlay}
          </View>
        </KeyboardAvoidingView>
      </View>
    );
  }

  return (
    <View
      testID="account-editor"
      accessibilityViewIsModal
      style={{ position: 'absolute', top: 0, left: 0, right: 0, bottom: 0, alignItems: 'center', justifyContent: 'center', backgroundColor: 'rgba(0,0,0,0.32)' }}
    >
      <View
        testID="account-editor-sheet"
        style={{ width: sheetSize.width, height: sheetSize.height, maxWidth: '100%', maxHeight: '100%', backgroundColor: theme.stage, overflow: 'hidden', borderWidth: 0 }}
      >
        <View style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.sm, paddingHorizontal: spacing.lg, paddingVertical: spacing.md, backgroundColor: theme.panel }}>
          <AppText {...typography.title}>{t('accountEditorTitle')}</AppText>
          <View style={{ flex: 1 }} />
          <PressableScale label={t('accountEditorDone')} onPress={actions.closeAccountEditor}>
            <Icon name="xmark.circle.fill" size={16} color={theme.secondary} />
          </PressableScale>
        </View>
        <View style={hairline} />
        <View style={{ flex: 1, flexDirection: 'row' }}>
          <View style={{ width: 240, backgroundColor: theme.panel }}>
            {listRows}
            <View style={{ height: 1, backgroundColor: listRule }} />
            {toolbar}
          </View>
          <View style={vline} />
          {formView}
        </View>
        <View style={hairline} />
        {footer(true)}
        {confirmOverlay}
      </View>
    </View>
  );
}
