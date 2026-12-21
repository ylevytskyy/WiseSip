import { useEffect, useRef } from 'react';
import { Platform } from 'react-native';
import { commandsFor, matchShortcut, performCommand } from '../kit/commands';
import type { Actions, ViewState } from './state';

/** Mac, iPhone and iPad browsers write Cmd; every other keyboard writes Ctrl (see `matchShortcut`). */
export const isMacKeyboard = (): boolean => typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform);

/**
 * The menu shortcuts of the macOS demo (src/kit/commands.ts) on the web: a key press runs the command its menu item has,
 * when that item would be enabled. React Native 0.88 has no hardware-key events on iOS (View.onKeyDown is typed but no native
 * side sends it), so an iPad keyboard needs a native module and is not covered here.
 */
export function useKeyboardCommands(state: ViewState, actions: Actions): void {
  const latest = useRef({ state, actions });
  // The key handler reads the latest state and actions; the ref is brought up to date after each render.
  useEffect(() => {
    latest.current = { state, actions };
  });
  useEffect(() => {
    if (Platform.OS !== 'web') return;
    const mac = isMacKeyboard();
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.isComposing) return;
      const id = matchShortcut(e, mac);
      if (!id) return;
      // The browser has its own meaning for some of these (bookmark, find); in the page they are the app's.
      e.preventDefault();
      if (e.repeat) return;
      const command = commandsFor(latest.current.state).find((c) => c.id === id);
      if (command) performCommand(command, latest.current.actions);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);
}
