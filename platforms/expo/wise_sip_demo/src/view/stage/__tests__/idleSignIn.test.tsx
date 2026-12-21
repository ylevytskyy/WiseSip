import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import { StageCentre } from '../AudioCallView';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The simulated phone with no accounts: unregistered and idle. */
async function empty() {
  const app = await startWebApp('?clock=2026-01-01T07:05:13&script=wait=3');
  await app.scriptDone;
  return toViewState(app.model);
}

async function render(onSignIn?: () => void) {
  const state = await empty();
  const root = createRoot();
  await act(async () => {
    root.render(
      <ThemeProvider mode="dark">
        <StageCentre state={state} onSignIn={onSignIn} />
      </ThemeProvider>,
    );
  });
  return root.container.queryAll((i) => i.props.accessibilityLabel === 'Sign in' && i.props.onClick);
}

describe('the sign-in button under the empty idle hero', () => {
  it('shows on the narrow layout, where the stage hands it the sidebar toggle', async () => {
    const presses: string[] = [];
    const [button] = await render(() => presses.push('x'));
    expect(button).toBeTruthy();
    await act(async () => button.props.onClick({}));
    expect(presses).toEqual(['x']);
  });

  it('is absent without the handler (the wide layout never passes one)', async () => {
    expect(await render()).toHaveLength(0);
  });
});
