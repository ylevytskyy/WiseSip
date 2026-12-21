import { act } from 'react';
import { Text } from 'react-native';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { toViewState } from '../../../model/viewState';
import { startWebApp } from '../../../model/web';
import { noActions, type ViewState } from '../../state';
import { Stage } from '../Stage';
import { VideoViewsProvider } from '../videoViews';

// The pulse rings loop an Animated timing forever, which outlives the test.
jest.mock('../../../design/components', () => ({ ...jest.requireActual('../../../design/components'), PulseRings: () => null }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const views = {
  Remote: ({ callId }: { callId: string }) => <Text testID="native-remote">{callId}</Text>,
  Preview: () => <Text testID="native-preview">preview</Text>,
};

const CLOCK = '&clock=2026-01-01T07:05:13';
async function launched(search: string): Promise<ViewState> {
  const app = await startWebApp(search + CLOCK);
  await app.scriptDone;
  return toViewState(app.model);
}
const oneCall = () => launched('?accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=4');
const twoCalls = () => launched('?accounts=1001:pw,1003:pw&script=wait=3,call-from=1001:1005,call-from=1003:1006,wait-calls=2,merge,wait=4');

async function render(state: ViewState, native: boolean) {
  const root = createRoot();
  const stage = <Stage state={state} actions={noActions} />;
  await act(async () => {
    root.render(<ThemeProvider mode="dark">{native ? <VideoViewsProvider value={views}>{stage}</VideoViewsProvider> : stage}</ThemeProvider>);
  });
  return root;
}
const find = (root: Awaited<ReturnType<typeof render>>, testID: string) => root.container.queryAll((i) => i.props.testID === testID);

describe('the stage with native video views', () => {
  it('draws the focus call remote picture and the local preview with the views it is given', async () => {
    const state = await oneCall();
    expect(state.call.hasRemotePicture).toBe(true);
    const root = await render(state, true);
    const [remote] = find(root, 'native-remote');
    expect(remote.props.children).toBe(state.call.rows[0].callId);
    expect(state.call.rows[0].callId).toMatch(/^1001@127\.0\.0\.1\/\d+$/);
    expect(find(root, 'native-preview')).toHaveLength(1);
    expect(find(root, 'local-preview')).toHaveLength(1);
  });

  it('keeps the placeholders when no views are given (the web)', async () => {
    const root = await render(await oneCall(), false);
    expect(find(root, 'native-remote')).toHaveLength(0);
    expect(find(root, 'native-preview')).toHaveLength(0);
    expect(find(root, 'local-preview')).toHaveLength(1);
  });

  it('draws one remote view per tile, each of its own call', async () => {
    const state = await twoCalls();
    expect(state.call.tiles).toHaveLength(2);
    const root = await render(state, true);
    // A test renderer lays nothing out: tell every view that wants its size that it has one.
    await act(async () => {
      for (const node of root.container.queryAll((i) => typeof i.props.onLayout === 'function')) {
        node.props.onLayout({ nativeEvent: { layout: { width: 900, height: 500 } } });
      }
    });
    const shown = find(root, 'native-remote').map((n) => n.props.children).sort();
    expect(shown).toEqual(state.call.rows.map((r) => r.callId).sort());
    expect(new Set(shown).size).toBe(2);
  });
});
