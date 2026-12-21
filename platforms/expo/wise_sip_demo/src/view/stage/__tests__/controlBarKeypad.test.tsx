import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { noActions, type Actions, type ViewState } from '../../state';
import { ControlBar } from '../ControlBar';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The simulated phone as 1001 in an answered call with 1003, on a frozen clock. */
async function inCall(): Promise<ViewState> {
  const app = await startWebApp('?accounts=1001:test1001&clock=2026-01-01T07:05:13&script=wait=3,call=1003,wait-calls=1');
  await app.scriptDone;
  return toViewState(app.model);
}

function spyActions(): Actions & { calls: [string, unknown[]][] } {
  const calls: [string, unknown[]][] = [];
  const spy = Object.fromEntries(Object.keys(noActions).map((k) => [k, (...args: unknown[]) => { calls.push([k, args]); }])) as unknown as Actions;
  return Object.assign(spy, { calls });
}

async function render(state: ViewState, actions: Actions = noActions) {
  const root = createRoot();
  const draw = (s: ViewState) => root.render(<ThemeProvider mode="dark"><ControlBar call={s.call} sentDigits={s.dialer.sentDigits} actions={actions} /></ThemeProvider>);
  await act(async () => draw(state));
  const pressable = (label: string) => root.container.queryAll((i) => i.props.accessibilityLabel === label && i.props.onClick);
  const panel = () => root.container.queryAll((i) => i.props.testID === 'keypad-panel');
  const text = () => panel().flatMap((n) => n.queryAll(() => true)).flatMap((i) => [i.props.children].flat()).filter((c): c is string => typeof c === 'string');
  const press = (label: string) => act(async () => pressable(label)[0].props.onClick({}));
  const redraw = (s: ViewState) => act(async () => draw(s));
  return { pressable, panel, text, press, redraw };
}

describe('the keypad of the control bar (Swift ControlBar keypad popover)', () => {
  it('opens the keypad with Send tones on the Keypad button and closes it on a second press', async () => {
    const bar = await render(await inCall());
    expect(bar.panel()).toHaveLength(0);
    await bar.press('Keypad');
    expect(bar.panel()).toHaveLength(1);
    expect(bar.text()).toContain('Send tones');
    // Native reads aria-expanded as accessibilityState.expanded; the web's aria-expanded is checked in e2e/keypad.spec.ts.
    expect(bar.pressable('Keypad')[0].props.accessibilityState.expanded).toBe(true);
    await bar.press('Keypad');
    expect(bar.panel()).toHaveLength(0);
  });

  it('sends the pressed key as a tone', async () => {
    const actions = spyActions();
    const bar = await render(await inCall(), actions);
    await bar.press('Keypad');
    await bar.press('5');
    expect(actions.calls).toEqual([['typeKey', ['5']]]);
  });

  it('shows the tones sent so far in place of Send tones', async () => {
    const s = await inCall();
    const bar = await render({ ...s, dialer: { ...s.dialer, sentDigits: '12#' } });
    await bar.press('Keypad');
    expect(bar.text()).toContain('12#');
    expect(bar.text()).not.toContain('Send tones');
  });

  it('closes the keypad when the call ends, and the next call starts with it closed', async () => {
    const s = await inCall();
    const bar = await render(s);
    await bar.press('Keypad');
    await bar.redraw({ ...s, call: { ...s.call, rows: [], status: { kind: 'idle' } } });
    expect(bar.panel()).toHaveLength(0);
    await bar.redraw(s);
    expect(bar.panel()).toHaveLength(0);
  });
});
