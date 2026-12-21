import { act } from 'react';
import { Dimensions } from 'react-native';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import type { ViewState } from '../../state';
import { AccountMenu } from '../AccountMenu';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** 1001 and 1002 registered on a frozen clock (the simulated registrar grants 3599 s). */
async function twoAccounts(): Promise<ViewState> {
  const app = await startWebApp('?accounts=1001:test1001,1002:test1002&clock=2026-01-01T07:05:13&script=wait=3');
  await app.scriptDone;
  return toViewState(app.model);
}

async function render(state: ViewState, onUnregister = () => {}, onClose = () => {}) {
  const root = createRoot();
  await act(async () =>
    root.render(
      <ThemeProvider mode="dark">
        <AccountMenu anchor={{ x: 0, y: 0, height: 20 }} accounts={state.accounts} onClose={onClose} onManageAccounts={() => {}} onUnregister={onUnregister} />
      </ThemeProvider>,
    ));
  const strings = () => root.container.queryAll(() => true).flatMap((i) => [i.props.children].flat()).filter((c): c is string => typeof c === 'string');
  const item = (label: string) => root.container.queryAll((i) => i.props.accessibilityLabel === label && i.props.onClick)[0];
  const all = (pred: (i: { props: Record<string, unknown> }) => boolean) => root.container.queryAll(pred);
  return { strings, item, all };
}

/** AccountMenu reads the window once at render: mock Dimensions around it. */
function windowWidth(width: number) {
  return jest.spyOn(Dimensions, 'get').mockReturnValue({ width, height: 812, scale: 3, fontScale: 1 });
}

describe('the account menu (Swift AccountChip menu)', () => {
  it('tells when each account registered and for how long, above the actions', async () => {
    const s = await twoAccounts();
    const { strings } = await render(s);
    const lines = strings().filter((x) => x.includes('Registered at'));
    expect(lines).toEqual(['1001@127.0.0.1: Registered at 07:05:13 for 59 min', '1002@127.0.0.1: Registered at 07:05:13 for 59 min']);
  });

  it('unregisters every account from Unregister and closes', async () => {
    const calls: string[] = [];
    const { item } = await render(await twoAccounts(), () => calls.push('unregister'), () => calls.push('close'));
    await act(async () => item('Unregister').props.onClick({}));
    expect(calls).toEqual(['unregister', 'close']);
  });

  it('opens Language in the same panel on a 375 window, with a back row and no flyout', async () => {
    const dim = windowWidth(375);
    try {
      const { strings, item, all } = await render(await twoAccounts());
      await act(async () => item('Language').props.onClick({}));
      expect(all((i) => i.props.testID === 'account-submenu')).toHaveLength(0);
      const lines = strings();
      expect(lines).toContain('Українська');
      expect(lines).toContain('Polski');
      // The back row takes the submenu's title; pressing it shows the main rows again.
      await act(async () => item('Language').props.onClick({}));
      expect(item('Appearance')).toBeTruthy();
      expect(item('Unregister')).toBeTruthy();
    } finally {
      dim.mockRestore();
    }
  });

  it('keeps the account-submenu flyout on a 1200 window', async () => {
    const dim = windowWidth(1200);
    try {
      const { item, all } = await render(await twoAccounts());
      await act(async () => item('Language').props.onClick({}));
      expect(all((i) => i.props.testID === 'account-submenu')).toHaveLength(1);
    } finally {
      dim.mockRestore();
    }
  });
});
