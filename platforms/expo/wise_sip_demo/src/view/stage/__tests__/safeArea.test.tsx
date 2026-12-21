import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { toViewState } from '../../../model/viewState';
import { startWebApp } from '../../../model/web';
import { InsetsContext } from '../../layout/insets';
import { noActions } from '../../state';
import { Stage } from '../Stage';

jest.mock('../../../design/components', () => ({ ...jest.requireActual('../../../design/components'), PulseRings: () => null }));
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const flat = (style: unknown): Record<string, number> => Object.assign({}, ...[style].flat(9).filter(Boolean));

async function render(search: string, insets: { top: number; right: number; bottom: number; left: number }) {
  const app = await startWebApp(search + '&clock=2026-01-01T07:05:13');
  await app.scriptDone;
  const root = createRoot();
  await act(async () => {
    root.render(
      <ThemeProvider mode="dark">
        <InsetsContext.Provider value={insets}>
          <Stage state={toViewState(app.model)} actions={noActions} />
        </InsetsContext.Provider>
      </ThemeProvider>,
    );
  });
  return root;
}
const find = (root: Awaited<ReturnType<typeof render>>, testID: string) => root.container.queryAll((i) => i.props.testID === testID);

describe('the stage inside the safe areas', () => {
  it('keeps the top buttons and the control bar clear of the status bar and the home indicator', async () => {
    const root = await render('?accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=4', { top: 47, right: 3, bottom: 34, left: 5 });
    const [layer] = find(root, 'stage-controls');
    expect(flat(layer.props.style)).toMatchObject({ paddingTop: 14 + 47, paddingBottom: 14 + 34, paddingLeft: 14 + 5, paddingRight: 14 + 3 });
  });

  it('keeps the call list below the top buttons and the status bar', async () => {
    const root = await render('?accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=4', { top: 47, right: 0, bottom: 34, left: 0 });
    const [layer] = find(root, 'stage-calls');
    expect(flat(layer.props.style).paddingTop).toBe(14 + 52 + 47);
  });

  it('is unchanged with no insets (the web and the macOS-like window)', async () => {
    const root = await render('?accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=4', { top: 0, right: 0, bottom: 0, left: 0 });
    expect(flat(find(root, 'stage-controls')[0].props.style)).toMatchObject({ paddingTop: 14, paddingBottom: 14 });
  });
});
