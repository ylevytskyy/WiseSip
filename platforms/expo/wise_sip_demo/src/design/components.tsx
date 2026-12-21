import { LinearGradient } from 'expo-linear-gradient';
import { useEffect, useState, type ReactNode } from 'react';
import { Animated, Easing, Platform, Pressable, Text, View, type Insets, type StyleProp, type TextStyle, type ViewStyle } from 'react-native';
import { Peer } from '../model/peer';
import { Icon, type IconName } from './icons';
import { withOpacity } from './palette';
import { useTheme } from './theme';
import { font, radius, spacing, typography, type FontSpec } from './tokens';

/** SwiftUI's `.continuous` corners have no twin here; a plain rounded corner stands in. */

// ---- text ------------------------------------------------------------------------------------------------------

type Tone = 'primary' | 'secondary' | 'tertiary' | 'stage' | 'stageSecondary';

export interface AppTextProps extends FontSpec {
  children: ReactNode;
  tone?: Tone;
  /** Overrides the tone with an explicit colour. */
  color?: string;
  lines?: number;
  tracking?: number;
  align?: TextStyle['textAlign'];
  style?: StyleProp<TextStyle>;
  testID?: string;
  /** Caps Dynamic Type growth (1.3): fixed-size controls stay inside their boxes at the largest sizes. */
  maxScale?: number;
}

/** Text in a Swift-style font and a palette tone. */
export function AppText({ children, tone = 'primary', color, lines, tracking, align, style, testID, maxScale = 1.3, ...spec }: AppTextProps) {
  const theme = useTheme();
  const colors: Record<Tone, string> = {
    primary: theme.primary,
    secondary: theme.secondary,
    tertiary: theme.tertiary,
    stage: theme.stageText,
    stageSecondary: theme.stageSecondaryText,
  };
  return (
    <Text
      testID={testID}
      numberOfLines={lines}
      maxFontSizeMultiplier={maxScale}
      style={[font(spec), { color: color ?? colors[tone], letterSpacing: tracking, textAlign: align }, style]}
    >
      {children}
    </Text>
  );
}

// ---- containers ------------------------------------------------------------------------------------------------

/** Swift DSCardModifier: the card fill with a hairline stroke. */
export function Card({ radius: r = radius.md, style, children }: { radius?: number; style?: StyleProp<ViewStyle>; children?: ReactNode }) {
  const theme = useTheme();
  return (
    <View style={[{ backgroundColor: theme.card, borderColor: theme.hairline, borderWidth: 1, borderRadius: r }, style]}>
      {children}
    </View>
  );
}

/** Swift DSGlassModifier: a translucent material with a hairline (blurred on the web). */
export function Glass({ radius: r = radius.md, style, children }: { radius?: number; style?: StyleProp<ViewStyle>; children?: ReactNode }) {
  const theme = useTheme();
  const blur = Platform.OS === 'web' ? ({ backdropFilter: 'blur(20px)' } as ViewStyle) : null;
  return (
    <View style={[{ backgroundColor: theme.glass, borderColor: theme.hairline, borderWidth: 1, borderRadius: r }, blur, style]}>
      {children}
    </View>
  );
}

/** A button that gives way a little under the pointer (Swift PressStyle). */
export function PressableScale({ onPress, disabled, expanded, style, children, label, hitSlop }: {
  onPress?: () => void;
  disabled?: boolean;
  /** A button that opens a panel: whether the panel is open, as a screen reader tells it (aria-expanded, which the web maps). */
  expanded?: boolean;
  style?: StyleProp<ViewStyle>;
  children: ReactNode;
  label?: string;
  /** Extra room the tap counts in without drawing bigger (the phone's 44 pt targets on small controls). */
  hitSlop?: number | Insets;
}) {
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={label}
      aria-expanded={expanded}
      disabled={disabled}
      onPress={onPress}
      hitSlop={hitSlop}
      style={({ pressed }) => [style, { transform: [{ scale: pressed ? 0.93 : 1 }], opacity: pressed ? 0.8 : 1 }]}
    >
      {children}
    </Pressable>
  );
}

// ---- form pieces -----------------------------------------------------------------------------------------------

/** Swift DSField: a labelled container for an input, with an optional leading symbol and error line. */
export function Field({ label, symbol, error, children }: { label?: string; symbol?: IconName; error?: string; children: ReactNode }) {
  const theme = useTheme();
  return (
    <View style={{ gap: spacing.xxs }}>
      {label ? <AppText {...typography.caption} tone="secondary">{label}</AppText> : null}
      <View
        style={{
          flexDirection: 'row', alignItems: 'center', gap: spacing.xs, paddingHorizontal: spacing.sm, minHeight: 30,
          backgroundColor: theme.input, borderRadius: radius.sm, borderWidth: 1, borderColor: error ? theme.red : theme.hairline,
        }}
      >
        {symbol ? (
          <View style={{ width: 14, alignItems: 'center' }}>
            <Icon name={symbol} size={11} color={theme.tertiary} />
          </View>
        ) : null}
        {children}
      </View>
      {error ? <AppText {...typography.caption} color={theme.red}>{error}</AppText> : null}
    </View>
  );
}

/** Brand-gradient primary action button (34 high). */
export function PrimaryButton({ title, symbol, onPress, disabled }: { title: string; symbol?: IconName; onPress?: () => void; disabled?: boolean }) {
  const theme = useTheme();
  return (
    <PressableScale label={title} onPress={onPress} disabled={disabled} style={{ opacity: disabled ? 0.45 : 1 }}>
      <LinearGradient
        colors={theme.brand}
        start={{ x: 0, y: 0 }}
        end={{ x: 1, y: 1 }}
        style={{ height: 34, borderRadius: radius.sm, paddingHorizontal: spacing.md, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: spacing.xs }}
      >
        {symbol ? <Icon name={symbol} size={12} color="white" weight="semibold" /> : null}
        <AppText size={13} weight="semibold" color="white">{title}</AppText>
      </LinearGradient>
    </PressableScale>
  );
}

/** Secondary / neutral (or destructive) action button (34 high). */
export function SecondaryButton({ title, symbol, destructive, onPress, disabled }: {
  title: string; symbol?: IconName; destructive?: boolean; onPress?: () => void; disabled?: boolean;
}) {
  const theme = useTheme();
  const tint = destructive ? theme.red : theme.primary;
  return (
    <PressableScale
      label={title}
      onPress={onPress}
      disabled={disabled}
      style={{
        height: 34, borderRadius: radius.sm, paddingHorizontal: spacing.md, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: spacing.xs,
        backgroundColor: destructive ? withOpacity(theme.red, 0.12) : theme.controlFill,
        borderWidth: 1, borderColor: destructive ? withOpacity(theme.red, 0.28) : theme.hairline, opacity: disabled ? 0.45 : 1,
      }}
    >
      {symbol ? <Icon name={symbol} size={12} color={tint} weight="medium" /> : null}
      <AppText size={13} weight="medium" color={tint}>{title}</AppText>
    </PressableScale>
  );
}

/** Compact section header with an optional trailing badge or count. */
export function SectionHeader({ title, trailing, trailingColor }: { title: string; trailing?: string; trailingColor?: string }) {
  return (
    <View style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.xs }}>
      <AppText size={11} weight="semibold" tone="secondary">{title}</AppText>
      <View style={{ flex: 1 }} />
      {trailing ? <AppText size={10} weight="semibold" tone="secondary" color={trailingColor}>{trailing}</AppText> : null}
    </View>
  );
}

/** A small label in a capsule: a codec, a transport, a state. */
export function Chip({ text, symbol, tint }: { text: string; symbol?: IconName; tint?: string }) {
  const theme = useTheme();
  const color = tint ?? theme.secondary;
  return (
    <View style={{ flexDirection: 'row', alignItems: 'center', gap: 4, alignSelf: 'flex-start', paddingHorizontal: 8, paddingVertical: 4, borderRadius: 999, backgroundColor: withOpacity(color, 0.14) }}>
      {symbol ? <Icon name={symbol} size={9} color={color} weight="bold" /> : null}
      <AppText size={10.5} weight="semibold" color={color} lines={1}>{text}</AppText>
    </View>
  );
}

// ---- brand, avatar, rings ----------------------------------------------------------------------------------------

/** The app's mark: a handset in a rounded square of the brand gradient. */
export function BrandMark({ size = 28 }: { size?: number }) {
  const theme = useTheme();
  return (
    <LinearGradient
      colors={theme.brand}
      start={{ x: 0, y: 0 }}
      end={{ x: 1, y: 1 }}
      style={[
        { width: size, height: size, borderRadius: size * 0.28, alignItems: 'center', justifyContent: 'center' },
        Platform.OS === 'web'
          ? ({ boxShadow: '0 ' + size * 0.1 + 'px ' + size * 0.3 + 'px ' + withOpacity(theme.violet, 0.45) } as ViewStyle)
          : { shadowColor: theme.violet, shadowOpacity: 0.45, shadowRadius: size * 0.3, shadowOffset: { width: 0, height: size * 0.1 } },
      ]}
    >
      <Icon name="phone.connection.fill" size={size * 0.5} color="white" weight="semibold" />
    </LinearGradient>
  );
}

function hsb(h: number, s: number, v: number): [number, number, number] {
  const f = (n: number) => {
    const k = (n + h * 6) % 6;
    return v - v * s * Math.max(0, Math.min(k, 4 - k, 1));
  };
  return [Math.round(f(5) * 255), Math.round(f(3) * 255), Math.round(f(1) * 255)];
}

/** A round picture of a peer: initials on a colour of its own, or a figure for a number. */
export function Avatar({ peer, size = 96 }: { peer: Peer; size?: number }) {
  const [r, g, b] = hsb(peer.hue, 0.55, 0.85);
  const initials = peer.initials;
  return (
    <LinearGradient
      colors={['rgba(' + r + ',' + g + ',' + b + ',1)', 'rgba(' + r + ',' + g + ',' + b + ',0.55)']}
      start={{ x: 0.5, y: 0 }}
      end={{ x: 0.5, y: 1 }}
      style={{ width: size, height: size, borderRadius: size / 2, alignItems: 'center', justifyContent: 'center', borderWidth: 1, borderColor: 'rgba(255,255,255,0.18)' }}
    >
      {initials === '' ? (
        <Icon name="person.fill" size={size * 0.46} color="white" />
      ) : (
        <AppText size={size * 0.38} weight="semibold" rounded color="white">{initials}</AppText>
      )}
    </LinearGradient>
  );
}

function Ring({ color, size, index, animated }: { color: string; size: number; index: number; animated: boolean }) {
  // Still, each ring stands part of the way out, staggered as the animation would have them (also what the web comparison sees).
  const [progress] = useState(() => new Animated.Value(animated ? 0 : index / 3));
  useEffect(() => {
    if (!animated) return;
    const loop = Animated.loop(
      Animated.sequence([
        Animated.timing(progress, { toValue: 1, duration: 2100, easing: Easing.out(Easing.quad), useNativeDriver: Platform.OS !== 'web', delay: index * 700 }),
        Animated.timing(progress, { toValue: 0, duration: 0, useNativeDriver: Platform.OS !== 'web' }),
      ]),
    );
    loop.start();
    return () => loop.stop();
  }, [animated, index, progress]);
  return (
    <Animated.View
      style={{
        position: 'absolute', width: size, height: size, borderRadius: size / 2, borderWidth: 2, borderColor: withOpacity(color, 0.5),
        transform: [{ scale: progress.interpolate({ inputRange: [0, 1], outputRange: [1, 1.9] }) }],
        opacity: progress.interpolate({ inputRange: [0, 1], outputRange: [0.8, 0] }),
      }}
    />
  );
}

/** Rings that leave an avatar while a call rings; still when `animated` is false. */
export function PulseRings({ color, size, animated = true }: { color: string; size: number; animated?: boolean }) {
  return (
    <View style={{ position: 'absolute', width: size, height: size, alignItems: 'center', justifyContent: 'center' }} pointerEvents="none">
      {[0, 1, 2].map((i) => (
        <Ring key={i} color={color} size={size} index={i} animated={animated} />
      ))}
    </View>
  );
}

// ---- keypad ----------------------------------------------------------------------------------------------------

const rows: [string, string][][] = [
  [['1', ' '], ['2', 'ABC'], ['3', 'DEF']],
  [['4', 'GHI'], ['5', 'JKL'], ['6', 'MNO']],
  [['7', 'PQRS'], ['8', 'TUV'], ['9', 'WXYZ']],
  [['*', ''], ['0', '+'], ['#', '']],
];

/** The twelve keys of a telephone. */
export function Keypad({ keySize = 52, onKey }: { keySize?: number; onKey?: (key: string) => void }) {
  const theme = useTheme();
  return (
    <View style={{ gap: 9, alignItems: 'center' }}>
      {rows.map((row) => (
        <View key={row[0][0]} style={{ flexDirection: 'row', gap: 14 }}>
          {row.map(([key, letters]) => (
            <PressableScale
              key={key}
              onPress={() => onKey?.(key)}
              label={key}
              style={{ width: keySize, height: keySize, borderRadius: keySize / 2, alignItems: 'center', justifyContent: 'center', backgroundColor: theme.controlFill, borderWidth: 1, borderColor: theme.hairline }}
            >
              <AppText size={keySize * 0.42} weight="medium" rounded maxScale={1} style={{ marginBottom: letters ? -1 : 0 }}>{key}</AppText>
              {letters ? <AppText size={keySize * 0.16} weight="semibold" tone="secondary" tracking={1} maxScale={1}>{letters}</AppText> : null}
            </PressableScale>
          ))}
        </View>
      ))}
    </View>
  );
}
