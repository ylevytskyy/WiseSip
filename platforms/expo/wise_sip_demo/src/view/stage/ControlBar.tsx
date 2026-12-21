import { useState } from 'react';
import { Platform, useWindowDimensions, View, type ViewStyle } from 'react-native';
import { AppText, Keypad, PressableScale } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { spacing } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { isCallActive, type Actions, type CallView } from '../state';
import { StageGlass as Glass, useStageInk } from './surface';

/** One round button with its label under it (Swift ControlButton). */
export function ControlButton({ symbol, label, isOn = false, expanded, fill, wide = false, disabled = false, compact = false, onPress }: {
  symbol: IconName;
  label: string;
  /** Drawn with inverted contrast when the switch is engaged. */
  isOn?: boolean;
  /** A button that opens a panel: whether it is open. */
  expanded?: boolean;
  fill?: string;
  wide?: boolean;
  disabled?: boolean;
  /** A phone narrower than 380 pt: the buttons sit closer so that the bar fits. */
  compact?: boolean;
  onPress?: () => void;
}) {
  const theme = useTheme();
  const light = theme.scheme === 'light';
  const ink = useStageInk();
  const iconColor = fill ? 'white' : isOn ? (light ? 'white' : 'black') : theme.primary;
  const background = fill ?? (isOn ? (light ? 'rgba(0,0,0,0.85)' : 'white') : theme.controlFill);
  return (
    <PressableScale onPress={onPress} disabled={disabled} expanded={expanded} label={label} style={{ minWidth: compact ? 44 : 54, alignItems: 'center', opacity: disabled ? 0.35 : 1 }}>
      <View style={{ alignItems: 'center', gap: 5 }}>
        <View style={{ width: wide ? 66 : 46, height: 46, borderRadius: 23, alignItems: 'center', justifyContent: 'center', backgroundColor: background }}>
          <Icon name={symbol} size={22} color={iconColor} weight="semibold" />
        </View>
        <AppText size={10} weight="medium" color={ink.secondary} lines={1} style={{ minWidth: 0 }}>{label}</AppText>
      </View>
    </PressableScale>
  );
}

/** The keypad over the control bar while its button is on: the tones sent so far and the twelve keys (Swift keypad popover). */
function KeypadPanel({ sentDigits, onKey }: { sentDigits: string; onKey: (key: string) => void }) {
  const ink = useStageInk();
  const none = sentDigits === '';
  return (
    <Glass testID="keypad-panel" radius={18} style={{ alignItems: 'center', gap: spacing.md, padding: spacing.lg }}>
      <View style={{ width: 190, height: 26, alignItems: 'center', justifyContent: 'center' }}>
        <AppText size={none ? 13 : 20} weight="medium" rounded lines={1} color={none ? ink.secondary : ink.text} style={{ maxWidth: 190 }}>
          {none ? t('stageControlSendTones') : sentDigits.slice(-16)}
        </AppText>
      </View>
      <Keypad keySize={50} onKey={onKey} />
    </Glass>
  );
}

/** The call's buttons, floating at the bottom of the stage, and the keypad above them while it is open (Swift ControlBar). */
export function ControlBar({ call, sentDigits, actions }: { call: CallView; sentDigits: string; actions: Actions }) {
  const theme = useTheme();
  const ink = useStageInk();
  const status = call.status;
  const compact = useWindowDimensions().width < 380;
  const active = isCallActive(call);
  const video = status.kind === 'active' && status.video;
  const held = status.kind === 'active' && status.held;
  const [showKeypad, setShowKeypad] = useState(false);
  // Swift: .onChange(of: active) { if !active { showKeypad = false } }, as a state adjusted while rendering.
  const [wasActive, setWasActive] = useState(active);
  if (wasActive !== active) {
    setWasActive(active);
    if (!active) setShowKeypad(false);
  }
  const keypadOpen = showKeypad && active;
  // Capture effect: cacheDisplay drops shadows.
  const shadow = Platform.OS === 'web' && !ink.flat ? ({ boxShadow: '0 8px 36px ' + withOpacity('rgba(0,0,0,1)', 0.35) } as ViewStyle) : {};
  return (
    <View style={{ alignItems: 'center', gap: spacing.md }}>
    {keypadOpen ? <KeypadPanel sentDigits={sentDigits} onKey={(key) => actions.typeKey(key)} /> : null}
    <Glass testID="control-bar" radius={26} style={[{ flexDirection: 'row', alignItems: 'flex-start', gap: compact ? 6 : 14, paddingHorizontal: compact ? 12 : 18, paddingTop: spacing.md, paddingBottom: 9 }, shadow]}>
      <ControlButton
        symbol={call.muted ? 'mic.slash.fill' : 'mic.fill'}
        label={t(call.muted ? 'stageControlUnmute' : 'stageControlMute')}
        isOn={call.muted}
        compact={compact}
        onPress={() => actions.toggleMute()}
      />
      {!active || video ? (
        <ControlButton
          symbol={call.cameraEnabled ? 'video.fill' : 'video.slash.fill'}
          label={t(call.cameraEnabled ? 'stageControlStopVideo' : 'stageControlStartVideo')}
          isOn={!call.cameraEnabled}
          compact={compact}
          onPress={() => actions.toggleCamera()}
        />
      ) : null}
      <ControlButton
        symbol={held ? 'play.fill' : 'pause.fill'}
        label={t(held ? 'stageControlResume' : 'stageControlHold')}
        isOn={held}
        disabled={!active}
        compact={compact}
        onPress={() => actions.toggleHold()}
      />
      <ControlButton symbol="circle.grid.3x3.fill" label={t('stageControlKeypad')} isOn={keypadOpen} expanded={keypadOpen} disabled={!active} compact={compact} onPress={() => setShowKeypad((open) => !open)} />
      <View style={{ width: 1, height: 46, backgroundColor: theme.hairline }} />
      <ControlButton symbol="phone.down.fill" label={t(active ? 'stageControlEnd' : 'stageControlCancel')} fill={theme.red} wide compact={compact} onPress={() => actions.hangUp()} />
    </Glass>
    </View>
  );
}
