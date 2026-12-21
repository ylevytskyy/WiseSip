// A sheet over the screen (Swift `.sheet`): from the top on a phone, a centred card on a wide window; and a small alert.
import type { ReactNode } from 'react';
import { Modal, Pressable, ScrollView, StyleSheet, Text, useWindowDimensions, View } from 'react-native';

import { layout } from '../../kit/navigation';
import { useTheme } from '../theme';

export interface ToolbarButton {
  title: string;
  onPress: () => void;
  disabled?: boolean;
  bold?: boolean;
  testID?: string;
}

interface SheetProps {
  title: string;
  leading?: ToolbarButton;
  trailing?: ToolbarButton;
  /** Called when the sheet goes without a button (Escape, a tap beside it, Android's back). */
  onDismiss: () => void;
  testID?: string;
  children: ReactNode;
}

function BarButton({ button }: { button: ToolbarButton }) {
  const { colors } = useTheme();
  return (
    <Pressable
      onPress={button.onPress}
      disabled={button.disabled}
      accessibilityRole="button"
      accessibilityState={{ disabled: !!button.disabled }}
      testID={button.testID}
      hitSlop={8}
    >
      <Text style={[styles.barButton, { color: button.disabled ? colors.secondary : colors.accent }, button.bold && styles.bold]}>
        {button.title}
      </Text>
    </Pressable>
  );
}

export function Sheet({ title, leading, trailing, onDismiss, testID, children }: SheetProps) {
  const { colors } = useTheme();
  const { width } = useWindowDimensions();
  const wide = layout(width) === 'split';
  return (
    <Modal transparent visible animationType="none" onRequestClose={onDismiss}>
      <View style={[styles.backdrop, { backgroundColor: colors.dim }, wide ? styles.centered : styles.top]}>
        <Pressable style={StyleSheet.absoluteFill} onPress={onDismiss} accessible={false} />
        <View
          style={[styles.sheet, { backgroundColor: colors.grouped }, wide ? styles.card : styles.phoneSheet]}
          testID={testID}
          accessibilityViewIsModal
        >
          <View style={styles.bar}>
            <View style={styles.barSide}>{leading ? <BarButton button={leading} /> : null}</View>
            <View style={[styles.barSide, styles.barTrailing]}>{trailing ? <BarButton button={trailing} /> : null}</View>
          </View>
          <Text style={[styles.title, { color: colors.text }]} accessibilityRole="header">
            {title}
          </Text>
          <ScrollView contentContainerStyle={styles.content} keyboardShouldPersistTaps="handled">
            {children}
          </ScrollView>
        </View>
      </View>
    </Modal>
  );
}

/** A grouped form section: an optional header, rounded rows, an optional footer. */
export function FormSection({ header, footer, children }: { header?: string; footer?: string; children: ReactNode }) {
  const { colors } = useTheme();
  return (
    <View style={styles.section}>
      {header ? <Text style={[styles.sectionHeader, { color: colors.secondary }]}>{header}</Text> : null}
      <View style={[styles.sectionBody, { backgroundColor: colors.background }]}>{children}</View>
      {footer ? <Text style={[styles.sectionFooter, { color: colors.secondary }]}>{footer}</Text> : null}
    </View>
  );
}

/** Swift `.alert` with one button. */
export function AlertDialog({ title, message, button, onClose }: { title: string; message: string; button: string; onClose: () => void }) {
  const { colors } = useTheme();
  return (
    <Modal transparent visible animationType="none" onRequestClose={onClose}>
      <View style={[styles.backdrop, styles.centered, { backgroundColor: colors.dim }]}>
        <View style={[styles.alert, { backgroundColor: colors.background }]} accessibilityRole="alert" testID="alert">
          <Text style={[styles.alertTitle, { color: colors.text }]}>{title}</Text>
          <Text style={[styles.alertMessage, { color: colors.text }]}>{message}</Text>
          <Pressable
            onPress={onClose}
            style={[styles.alertButton, { borderTopColor: colors.separator }]}
            accessibilityRole="button"
            testID="alert-ok"
          >
            <Text style={[styles.barButton, styles.bold, { color: colors.accent }]}>{button}</Text>
          </Pressable>
        </View>
      </View>
    </Modal>
  );
}

const styles = StyleSheet.create({
  backdrop: { flex: 1 },
  centered: { alignItems: 'center', justifyContent: 'center' },
  top: { justifyContent: 'flex-end' },
  sheet: { overflow: 'hidden' },
  phoneSheet: { height: '94%', borderTopLeftRadius: 16, borderTopRightRadius: 16 },
  card: { width: 540, maxWidth: '90%', maxHeight: '85%', minHeight: 360, borderRadius: 16 },
  bar: { flexDirection: 'row', justifyContent: 'space-between', paddingHorizontal: 20, paddingTop: 16, minHeight: 44 },
  barSide: { flex: 1, flexDirection: 'row' },
  barTrailing: { justifyContent: 'flex-end' },
  barButton: { fontSize: 17 },
  bold: { fontWeight: '600' },
  title: { fontSize: 34, fontWeight: '700', paddingHorizontal: 20, paddingTop: 4, paddingBottom: 8 },
  content: { paddingHorizontal: 20, paddingBottom: 30, gap: 4 },
  section: { marginTop: 14 },
  sectionHeader: { fontSize: 15, fontWeight: '600', paddingHorizontal: 16, paddingBottom: 6 },
  sectionBody: { borderRadius: 12, overflow: 'hidden' },
  sectionFooter: { fontSize: 13, paddingHorizontal: 16, paddingTop: 6 },
  alert: { width: 280, borderRadius: 14, paddingTop: 18, alignItems: 'center', overflow: 'hidden' },
  alertTitle: { fontSize: 17, fontWeight: '600', paddingHorizontal: 16 },
  alertMessage: { fontSize: 13, textAlign: 'center', paddingHorizontal: 16, paddingTop: 4, paddingBottom: 16 },
  alertButton: { alignSelf: 'stretch', alignItems: 'center', paddingVertical: 11, borderTopWidth: StyleSheet.hairlineWidth },
});
