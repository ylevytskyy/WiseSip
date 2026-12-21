import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useWindowDimensions, View } from 'react-native';
import { useTheme } from '../design/theme';
import { layout } from '../design/tokens';
import { Inspector } from './inspector/Inspector';
import { Sidebar } from './sidebar/Sidebar';
import { AccountEditor } from './editor/AccountEditor';
import { isWide, panelAfterResize, togglePanel, type Panel } from './layout/breakpoint';
import { InsetsProvider } from './layout/insets';
import { NarrowContext, PanelLayer } from './layout/NarrowShell';
import { IncomingOverlay } from './stage/IncomingOverlay';
import { Stage } from './stage/Stage';
import { noActions, type Actions, type ViewState } from './state';

/**
 * From 1000 pt wide, the three panes of the Swift ContentView: sidebar 272, stage (flex, at least 440), inspector 288, 1 px hairlines.
 * Narrower, the stage fills the window and the two top buttons open the sidebar and the inspector as panels over it.
 */
export function Shell({ state, actions = noActions }: { state: ViewState; actions?: Actions }) {
  return (
    <InsetsProvider>
      <Panes state={state} actions={actions} />
    </InsetsProvider>
  );
}

function Panes({ state, actions }: { state: ViewState; actions: Actions }) {
  const { width } = useWindowDimensions();
  const [panel, setPanel] = useState<Panel | null>(null);
  const lastWidth = useRef(width);
  useEffect(() => {
    const from = lastWidth.current;
    lastWidth.current = width;
    setPanel((open) => panelAfterResize(open, from, width));
  }, [width]);
  const close = useCallback(() => setPanel(null), []);
  const narrow = !isWide(width);
  const narrowState = useMemo<ViewState>(
    () => ({ ...state, window: { showSidebar: panel === 'sidebar', showInspector: panel === 'inspector' } }),
    [state, panel],
  );
  const narrowActions = useMemo<Actions>(
    () => ({
      ...actions,
      toggleSidebar: () => setPanel((open) => togglePanel(open, 'sidebar')),
      toggleInspector: () => setPanel((open) => togglePanel(open, 'inspector')),
      // A call or a redial from the sidebar panel hands the window to the stage.
      call: (video) => {
        setPanel(null);
        actions.call(video);
      },
      redial: (id) => {
        setPanel(null);
        actions.redial(id);
      },
    }),
    [actions],
  );
  const theme = useTheme();
  const ringing = state.call.rows.some((r) => r.phase === 'incoming');
  const overlays = (
    <>
      {ringing ? <IncomingOverlay state={state} actions={actions} /> : null}
      {state.accountEditor ? <AccountEditor state={state} actions={actions} /> : null}
    </>
  );
  if (narrow) {
    return (
      <NarrowContext.Provider value>
        <View style={{ flex: 1, backgroundColor: theme.stage, overflow: 'hidden' }}>
          <View style={{ flex: 1 }}>
            <Stage state={narrowState} actions={narrowActions} />
          </View>
          <PanelLayer
            open={panel}
            width={width}
            onClose={close}
            sidebar={<Sidebar state={state} actions={narrowActions} />}
            inspector={<Inspector state={state} actions={actions} />}
          />
          {overlays}
        </View>
      </NarrowContext.Provider>
    );
  }
  const hairline = { position: 'absolute', top: 0, bottom: 0, width: layout.hairline, backgroundColor: theme.hairline } as const;
  return (
    <View style={{ flex: 1, flexDirection: 'row', backgroundColor: theme.stage, overflow: 'hidden' }}>
      {state.window.showSidebar ? (
        <View style={{ width: layout.sidebarWidth }}>
          <Sidebar state={state} actions={actions} />
          <View style={[hairline, { right: 0 }]} />
        </View>
      ) : null}
      <View style={{ flex: 1, minWidth: layout.stageMinWidth }}>
        <Stage state={state} actions={actions} />
      </View>
      {state.window.showInspector ? (
        <View style={{ width: layout.inspectorWidth }}>
          <Inspector state={state} actions={actions} />
          <View style={[hairline, { left: 0 }]} />
        </View>
      ) : null}
      {overlays}
    </View>
  );
}
