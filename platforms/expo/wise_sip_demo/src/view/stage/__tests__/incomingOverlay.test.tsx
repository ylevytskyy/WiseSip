import { act } from 'react';
import { StyleSheet } from 'react-native';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { noActions, type ViewState } from '../../state';
import { IncomingOverlay } from '../IncomingOverlay';
import * as surface from '../surface';

// The pulse rings loop an Animated timing forever, which outlives the test.
jest.mock('../../../design/components', () => ({ ...jest.requireActual('../../../design/components'), PulseRings: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The states the overlay draws: the simulated phone on a frozen clock, idle or with the far end 1003 ringing. */
async function launched(search: string): Promise<ViewState> {
  const app = await startWebApp(search);
  await app.scriptDone;
  return toViewState(app.model);
}
const CLOCK = '&clock=2026-01-01T07:05:13';
const idle = () => launched('?accounts=1001:test1001' + CLOCK + '&script=wait=3');
const incoming = () => launched('?accounts=1001:test1001&incoming=1003:6' + CLOCK + '&script=wait=8');

async function render(state: ViewState, flat: boolean) {
  const root = createRoot();
  await act(async () => {
    root.render(
      <ThemeProvider mode="dark">
        <surface.FlatProvider value={flat}>
          <IncomingOverlay state={state} actions={noActions} />
        </surface.FlatProvider>
      </ThemeProvider>,
    );
  });
  return root;
}

const overlayStyle = (root: Awaited<ReturnType<typeof render>>) => {
  const [node] = root.container.queryAll((i) => i.props.testID === 'incomingoverlay');
  return StyleSheet.flatten(node.props.style);
};

describe('IncomingOverlay', () => {
  it('reads every hook before it returns when no call rings', async () => {
    const spy = jest.spyOn(surface, 'useFlat');
    await render(await idle(), false);
    expect(spy).toHaveBeenCalled();
    spy.mockRestore();
  });

  it('draws the fitted material grey only in a flat capture', async () => {
    const flat = overlayStyle(await render(await incoming(), true));
    expect(flat.backgroundColor).toBe('rgba(41,41,41,0.4)');
  });

  it('follows Swift by default: no fitted grey under the stage tint', async () => {
    const glass = overlayStyle(await render(await incoming(), false));
    expect(glass.backgroundColor).toBe('transparent');
  });
});
