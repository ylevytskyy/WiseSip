import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { noActions, type Actions, type ViewState } from '../../state';
import { Sidebar } from '../Sidebar';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The web build launched with nothing registered: the state the sign-in form is drawn for. */
async function signedOut(): Promise<ViewState> {
  const app = await startWebApp('');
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
  await act(async () => {
    root.render(<ThemeProvider mode="dark"><Sidebar state={state} actions={actions} /></ThemeProvider>);
  });
  const byLabel = (label: string) => root.container.queryAll((i) => i.props.accessibilityLabel === label && (i.props.onClick || i.props.onChangeText));
  const text = () => root.container.queryAll(() => true).flatMap((i) => [i.props.children].flat()).filter((c): c is string => typeof c === 'string').join('\n');
  return { root, byLabel, text };
}

describe('the sign-in form in the sidebar while nothing is registered', () => {
  it('passes what is typed into User, Password, Server and Port to the model', async () => {
    const actions = spyActions();
    const { byLabel } = await render(await signedOut(), actions);
    await act(async () => {
      byLabel('User')[0].props.onChangeText('1001');
      byLabel('Password')[0].props.onChangeText('test1001');
      byLabel('Server')[0].props.onChangeText('192.168.0.5');
      byLabel('Port')[0].props.onChangeText('5070');
    });
    expect(actions.calls).toEqual([
      ['setSignIn', [{ user: '1001' }]], ['setSignIn', [{ password: 'test1001' }]], ['setSignIn', [{ server: '192.168.0.5' }]], ['setSignIn', [{ portText: '5070' }]],
    ]);
  });

  it('disables Register until the form can register, then registers on press', async () => {
    const empty = await signedOut();
    const off = await render(empty, spyActions());
    expect(off.byLabel('Register')[0].props.accessibilityState.disabled).toBe(true);
    const actions = spyActions();
    const ready = await render({ ...empty, signIn: { ...empty.signIn, user: '1001', server: '127.0.0.1', canRegister: true } }, actions);
    await act(async () => ready.byLabel('Register')[0].props.onClick({}));
    expect(actions.calls).toEqual([['register', []]]);
  });

  it('shows Connecting… Cancel while registering, which cancels', async () => {
    const s = await signedOut();
    const actions = spyActions();
    const { byLabel } = await render({ ...s, signIn: { ...s.signIn, busy: true } }, actions);
    expect(byLabel('Register')).toEqual([]);
    await act(async () => byLabel('Connecting… Cancel')[0].props.onClick({}));
    expect(actions.calls).toEqual([['cancelRegister', []]]);
  });

  it('shows the refusal, the switched-off note, and picks a saved profile', async () => {
    const s = await signedOut();
    const actions = spyActions();
    const { byLabel, text } = await render({
      ...s,
      signIn: { ...s.signIn, failure: 'Forbidden (403)', noneOn: true, profiles: [{ id: 'a', label: 'Alice (1171)' }, { id: 'b', label: 'Bob (1172)' }], selectedProfileId: 'a' },
    }, actions);
    expect(text()).toContain('Forbidden (403)');
    expect(text()).toContain('Switch an account on to make calls');
    await act(async () => byLabel('Bob (1172)')[0].props.onClick({}));
    expect(actions.calls).toEqual([['selectSignInProfile', ['b']]]);
  });

  it('locks the fields while registering and hides the password', async () => {
    const s = await signedOut();
    const { byLabel } = await render({ ...s, signIn: { ...s.signIn, busy: true } }, spyActions());
    for (const label of ['User', 'Password', 'Server', 'Port']) expect(byLabel(label)[0].props.editable).toBe(false);
    expect(byLabel('Password')[0].props.secureTextEntry).toBe(true);
  });

  it('shows no profile picker for a single saved profile', async () => {
    const s = await signedOut();
    const { byLabel } = await render({ ...s, signIn: { ...s.signIn, profiles: [{ id: 'a', label: 'Alice (1171)' }] } }, spyActions());
    expect(byLabel('Alice (1171)')).toEqual([]);
  });

  it('registers on Return in Server or Port when the form can register', async () => {
    const s = await signedOut();
    const actions = spyActions();
    const { byLabel } = await render({ ...s, signIn: { ...s.signIn, user: '1001', server: '127.0.0.1', canRegister: true } }, actions);
    await act(async () => {
      byLabel('Server')[0].props.onSubmitEditing?.();
      byLabel('Port')[0].props.onSubmitEditing?.();
    });
    expect(actions.calls).toEqual([['register', []], ['register', []]]);
    const blocked = spyActions();
    const off = await render(s, blocked);
    await act(async () => off.byLabel('Port')[0].props.onSubmitEditing?.());
    expect(blocked.calls).toEqual([]);
  });

  it('switches the transport to TCP and opens the account editor', async () => {
    const actions = spyActions();
    const { byLabel } = await render(await signedOut(), actions);
    await act(async () => byLabel('TCP')[0].props.onClick({}));
    await act(async () => byLabel('Manage Accounts…')[0].props.onClick({}));
    expect(actions.calls).toEqual([['setSignIn', [{ tcp: true }]], ['openAccountEditor', []]]);
  });
});
