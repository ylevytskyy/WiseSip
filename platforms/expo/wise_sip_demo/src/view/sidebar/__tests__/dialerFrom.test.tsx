import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { noActions, type Actions, type ViewState } from '../../state';
import { Dialer } from '../Dialer';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The simulated phone with two accounts, 1001 and 1002, both registered. */
async function twoAccounts(): Promise<ViewState> {
  const app = await startWebApp('?accounts=1001:test1001,1002:test1002&clock=2026-01-01T07:05:13&script=wait=3');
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
  const draw = (s: ViewState) => root.render(<ThemeProvider mode="dark"><Dialer state={s} actions={actions} /></ThemeProvider>);
  await act(async () => draw(state));
  const redraw = (s: ViewState) => act(async () => draw(s));
  const pressable = (label: string) => root.container.queryAll((i) => i.props.accessibilityLabel === label && i.props.onClick);
  const press = (label: string) => act(async () => pressable(label)[0].props.onClick({}));
  return { pressable, press, redraw };
}

describe('the Call from picker of the dialer (Swift DialerView Picker)', () => {
  it('lists the accounts on a press and calls from the one chosen', async () => {
    const s = await twoAccounts();
    expect(s.accounts.map((a) => a.label)).toEqual(['1001@127.0.0.1', '1002@127.0.0.1']);
    const actions = spyActions();
    const dialer = await render(s, actions);
    expect(dialer.pressable('1002@127.0.0.1')).toHaveLength(0);
    await dialer.press('Call from');
    await dialer.press('1002@127.0.0.1');
    expect(actions.calls).toEqual([['setDialFrom', [s.accounts[1].id]]]);
    expect(dialer.pressable('1002@127.0.0.1')).toHaveLength(0);
  });

  it('forgets an open list when an account goes away, so it does not reopen when one comes back', async () => {
    const s = await twoAccounts();
    const dialer = await render(s, noActions);
    await dialer.press('Call from');
    await dialer.redraw({ ...s, accounts: s.accounts.slice(0, 1) });
    await dialer.redraw(s);
    expect(dialer.pressable('1002@127.0.0.1')).toHaveLength(0);
  });
});
