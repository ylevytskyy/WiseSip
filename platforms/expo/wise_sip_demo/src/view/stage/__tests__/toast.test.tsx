import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { noActions, type ViewState } from '../../state';
import { Stage } from '../Stage';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The simulated phone registered as 1001 and idle on a frozen clock. */
async function idle(): Promise<ViewState> {
  const app = await startWebApp('?accounts=1001:test1001&clock=2026-01-01T07:05:13&script=wait=3');
  await app.scriptDone;
  return toViewState(app.model);
}

async function render(state: ViewState) {
  const root = createRoot();
  await act(async () => {
    root.render(<ThemeProvider mode="dark"><Stage state={state} actions={noActions} /></ThemeProvider>);
  });
  const toasts = () => root.container.queryAll((i) => i.props.testID === 'toast');
  /** The words inside the toast only. */
  const text = () => toasts().flatMap((n) => n.queryAll(() => true)).flatMap((i) => [i.props.children].flat()).filter((c): c is string => typeof c === 'string').join('\n');
  return { root, toasts, text };
}

describe('the toast over the stage (Swift StageView toast)', () => {
  it('shows the toast of the state in words, its arguments filled in', async () => {
    const s = await idle();
    const { toasts, text } = await render({ ...s, toast: { key: 'toastHoldRefused', args: ['merged'], symbol: 'exclamationmark.triangle.fill' } });
    expect(toasts()).toHaveLength(1);
    expect(text()).toContain('The hold or resume was refused (merged)');
  });

  it('is announced to a screen reader and lets touches through to the calls under it', async () => {
    const s = await idle();
    const { root } = await render({ ...s, toast: { key: 'toastMissedCall', args: [], symbol: 'phone.arrow.down.left' } });
    const [alert] = root.container.queryAll((i) => i.props.accessibilityRole === 'alert');
    expect(alert).toBeDefined();
    expect(alert.props.accessibilityLabel).toBe('Missed call');
    const wrapper = root.container.queryAll((i) => i.props.testID === 'toast-layer')[0];
    expect(wrapper.props.pointerEvents).toBe('none');
  });

  it('shows no toast while the state has none', async () => {
    const { toasts } = await render(await idle());
    expect(toasts()).toHaveLength(0);
  });
});
