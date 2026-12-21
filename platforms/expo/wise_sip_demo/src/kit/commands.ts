import type { L10nKey } from '../l10n/strings';
import { isCallActive, type Actions, type ViewState } from '../view/state';

export type CommandId =
  | 'manageAccounts' | 'videoCall' | 'audioCall' | 'mute' | 'camera' | 'hold' | 'merge' | 'hangUp' | 'toggleSidebar' | 'toggleInspector';

/** A Swift keyboardShortcut: the key and its modifiers (command is Cmd, control Ctrl, option Opt). */
export interface Shortcut {
  key: string;
  /** KeyboardEvent.code, used when Option changes what the key types. */
  code: string;
  command?: boolean;
  control?: boolean;
  option?: boolean;
  shift?: boolean;
}

export interface Command {
  id: CommandId;
  title: L10nKey;
  shortcut: Shortcut;
  enabled: boolean;
}

const cmd = (key: string, code: string, more: Partial<Shortcut> = {}): Shortcut => ({ key, code, command: true, ...more });

/**
 * Every item of the macOS menu bar (CallCommands in WiseSipDemoApp.swift), in menu order, with the title the Swift item has in this
 * state and the Swift enabled rule: Video and Audio Call `canCall`; Hold `isCallActive`; Merge `board.canMerge`; Hang Up
 * `isCallActive || isRingingOut`. Mute, Stop Video and the two pane items are always on.
 */
export function commandsFor(state: ViewState): Command[] {
  const { call } = state;
  const focus = call.rows.find((r) => r.id === call.focusId);
  const held = focus?.mode === 'held' || (call.status.kind === 'active' && call.status.held);
  const ringingOut = call.status.kind === 'ringingOut';
  return [
    { id: 'manageAccounts', title: 'menuManageAccounts', shortcut: cmd(',', 'Comma'), enabled: true },
    { id: 'videoCall', title: 'menuVideoCall', shortcut: cmd('d', 'KeyD'), enabled: state.dialer.canCall },
    { id: 'audioCall', title: 'menuAudioCall', shortcut: cmd('d', 'KeyD', { shift: true }), enabled: state.dialer.canCall },
    { id: 'mute', title: call.muted ? 'menuUnmute' : 'menuMute', shortcut: cmd('m', 'KeyM', { shift: true }), enabled: true },
    { id: 'camera', title: call.cameraEnabled ? 'menuStopVideo' : 'menuStartVideo', shortcut: cmd('v', 'KeyV', { shift: true }), enabled: true },
    { id: 'hold', title: held ? 'menuResume' : 'menuHold', shortcut: cmd('h', 'KeyH', { shift: true }), enabled: isCallActive(call) },
    { id: 'merge', title: 'callsActionMerge', shortcut: cmd('g', 'KeyG', { shift: true }), enabled: call.canMerge },
    { id: 'hangUp', title: ringingOut ? 'menuCancelCall' : 'menuHangUp', shortcut: cmd('.', 'Period'), enabled: isCallActive(call) || ringingOut },
    { id: 'toggleSidebar', title: state.window.showSidebar ? 'menuHideDialer' : 'menuShowDialer', shortcut: cmd('s', 'KeyS', { control: true }), enabled: true },
    { id: 'toggleInspector', title: state.window.showInspector ? 'menuHideInspector' : 'menuShowInspector', shortcut: cmd('i', 'KeyI', { option: true }), enabled: true },
  ];
}

/** Does what the menu item does; a disabled item does nothing. */
export function performCommand(command: Command, actions: Actions): void {
  if (!command.enabled) return;
  switch (command.id) {
    case 'manageAccounts': return actions.openAccountEditor();
    case 'videoCall': return actions.call(true);
    case 'audioCall': return actions.call(false);
    case 'mute': return actions.toggleMute();
    case 'camera': return actions.toggleCamera();
    case 'hold': return actions.toggleHold();
    case 'merge': return actions.merge();
    case 'hangUp': return actions.hangUp();
    case 'toggleSidebar': return actions.toggleSidebar();
    case 'toggleInspector': return actions.toggleInspector();
  }
}

/** The part of a KeyboardEvent the shortcuts read. */
export interface KeyInput {
  key: string;
  code: string;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

/**
 * The modifiers a keyboard needs for a shortcut. On a Mac they are the Swift ones. Elsewhere Cmd becomes Ctrl, and Control and Option
 * both become Alt (Ctrl+Cmd+S would otherwise need Ctrl twice): Ctrl+Alt+S and Ctrl+Alt+I.
 */
function modifiers(s: Shortcut, mac: boolean) {
  return mac
    ? { meta: !!s.command, ctrl: !!s.control, alt: !!s.option, shift: !!s.shift }
    : { meta: false, ctrl: !!s.command, alt: !!s.control || !!s.option, shift: !!s.shift };
}

/** Which command a key press is, by the shortcuts of `commandsFor`. */
export function matchShortcut(event: KeyInput, mac: boolean): CommandId | undefined {
  // The enabled flag does not matter for the shortcut table; a state with nothing open gives it.
  for (const c of shortcutTable) {
    const m = modifiers(c.shortcut, mac);
    if (event.metaKey !== m.meta || event.ctrlKey !== m.ctrl || event.altKey !== m.alt || event.shiftKey !== m.shift) continue;
    // Option changes what a key types (Opt+I is a dead key): then the physical key decides.
    const same = event.altKey ? event.code === c.shortcut.code : event.key.toLowerCase() === c.shortcut.key;
    if (same) return c.id;
  }
  return undefined;
}

/** The shortcut as a menu writes it: ⇧⌘D on a Mac, Ctrl+Shift+D elsewhere. */
export function shortcutLabel(s: Shortcut, mac: boolean): string {
  const key = s.key.toUpperCase();
  if (mac) return (s.control ? '⌃' : '') + (s.option ? '⌥' : '') + (s.shift ? '⇧' : '') + (s.command ? '⌘' : '') + key;
  const m = modifiers(s, false);
  return [m.ctrl ? 'Ctrl' : '', m.alt ? 'Alt' : '', m.shift ? 'Shift' : '', key].filter(Boolean).join('+');
}

const shortcutTable: Command[] = commandsFor({
  call: { rows: [], status: { kind: 'idle' }, canMerge: false, muted: false, cameraEnabled: true },
  dialer: { canCall: false },
  window: { showSidebar: true, showInspector: true },
} as unknown as ViewState);
