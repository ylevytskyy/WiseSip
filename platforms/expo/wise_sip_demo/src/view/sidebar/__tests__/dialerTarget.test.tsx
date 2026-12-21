import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { noActions, type Actions, type ViewState } from '../../state';
import { Dialer } from '../Dialer';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The simulated phone registered as 1001 and idle. */
async function idle(): Promise<ViewState> {
  const app = await startWebApp('?accounts=1001:test1001&clock=2026-01-01T07:05:13&script=wait=3');
  await app.scriptDone;
  return toViewState(app.model);
}

function spyActions(): Actions & { calls: [string, unknown[]][] } {
  const calls: [string, unknown[]][] = [];
  const spy = Object.fromEntries(Object.keys(noActions).map((k) => [k, (...args: unknown[]) => { calls.push([k, args]); }])) as unknown as Actions;
  return Object.assign(spy, { calls });
}

async function render(state: ViewState, actions: Actions) {
  const root = createRoot();
  await act(async () => root.render(<ThemeProvider mode="dark"><Dialer state={state} actions={actions} /></ThemeProvider>));
  const field = () => root.container.queryAll((i) => i.props.accessibilityLabel === 'Number or SIP address' && i.props.onChangeText)[0];
  return { field };
}

describe('the number line of the dialer (Swift DialerView TextField)', () => {
  it('passes a typed SIP address to the model', async () => {
    const actions = spyActions();
    const { field } = await render(await idle(), actions);
    await act(async () => field().props.onChangeText('alice@example.com'));
    expect(actions.calls).toEqual([['setTarget', ['alice@example.com']]]);
  });

  it('places a video call on Return', async () => {
    const actions = spyActions();
    const s = await idle();
    const { field } = await render({ ...s, dialer: { ...s.dialer, target: '1003' } }, actions);
    await act(async () => field().props.onSubmitEditing({}));
    expect(actions.calls).toEqual([['call', [true]]]);
  });
});
