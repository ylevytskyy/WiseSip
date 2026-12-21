import { createContext, useContext, useMemo, type ReactNode } from 'react';
import { Platform } from 'react-native';
import { initialWindowMetrics, SafeAreaProvider, useSafeAreaInsets } from 'react-native-safe-area-context';

/** The room the system takes at each edge of the window: status bar and notch, home indicator, rounded corners, landscape sides. */
export interface Insets {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

export const noInsets: Insets = { top: 0, right: 0, bottom: 0, left: 0 };

export const InsetsContext = createContext<Insets>(noInsets);
export const useInsets = (): Insets => useContext(InsetsContext);

/** The web has no notch: `?insets=47,0,34,0` (top, right, bottom, left) draws the window as a phone with one would. */
export function parseInsets(search: string): Insets | undefined {
  const raw = new URLSearchParams(search).get('insets');
  if (raw === null) return undefined;
  const parts = raw.split(',');
  if (parts.length !== 4 || !parts.every((p) => /^\d+(\.\d+)?$/.test(p))) return undefined;
  const [top, right, bottom, left] = parts.map(Number);
  return { top, right, bottom, left };
}

/** Where a panel of the narrow layout starts: under the two top buttons (14 margin, 28 high, 8 gap) and the status bar. */
export const panelTop = (insets: Insets): number => insets.top + 14 + 28 + 8;

function FromSystem({ children }: { children: ReactNode }) {
  const system = useSafeAreaInsets();
  const insets = useMemo<Insets>(() => {
    const wanted = Platform.OS === 'web' && typeof window !== 'undefined' ? parseInsets(window.location.search) : undefined;
    return wanted ?? { top: system.top, right: system.right, bottom: system.bottom, left: system.left };
  }, [system.top, system.right, system.bottom, system.left]);
  return <InsetsContext.Provider value={insets}>{children}</InsetsContext.Provider>;
}

// A provider with no initial metrics draws nothing until the native view reports; the zero fallback keeps the web and the tests drawing.
const fallback = { frame: { x: 0, y: 0, width: 0, height: 0 }, insets: noInsets };

/** Gives every view the safe-area insets of the system (the web: none, or the address's insets=). */
export function InsetsProvider({ children }: { children: ReactNode }) {
  return (
    <SafeAreaProvider initialMetrics={initialWindowMetrics ?? fallback} style={{ flex: 1 }}>
      <FromSystem>{children}</FromSystem>
    </SafeAreaProvider>
  );
}
