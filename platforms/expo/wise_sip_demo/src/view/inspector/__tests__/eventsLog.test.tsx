import * as Clipboard from 'expo-clipboard';
import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { noActions, type Actions, type LogEntryView } from '../../state';
import { EventsLog } from '../EventsLog';

// The system clipboard is the boundary: the test reads what was put there.
jest.mock('expo-clipboard', () => ({ setStringAsync: jest.fn(async () => true) }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const LOG: LogEntryView[] = [
  { id: 1, time: '07:05:13', kind: 'info', text: 'WiseSipDemo started' },
  { id: 2, time: '07:05:20', kind: 'call', text: '1001: call ended (localHangUp): ENDED reason=local-bye duration=2.0' },
];

async function render(log: LogEntryView[], actions: Actions) {
  const root = createRoot();
  await act(async () => root.render(<ThemeProvider mode="dark"><EventsLog log={log} actions={actions} /></ThemeProvider>));
  const button = (label: string) => root.container.queryAll((i) => i.props.accessibilityLabel === label && i.props.onClick)[0];
  return { button };
}

describe('the events log of the inspector (Swift EventLogView)', () => {
  it('copies every event, one line each with its time and its whole text', async () => {
    const { button } = await render(LOG, noActions);
    await act(async () => button('Copy the events').props.onClick({}));
    expect(Clipboard.setStringAsync).toHaveBeenCalledWith('07:05:13 WiseSipDemo started\n07:05:20 1001: call ended (localHangUp): ENDED reason=local-bye duration=2.0');
  });

  it('offers neither Copy nor Clear while the log is empty', async () => {
    const { button } = await render([], noActions);
    expect(button('Copy the events').props.accessibilityState.disabled).toBe(true);
    expect(button('Clear the events').props.accessibilityState.disabled).toBe(true);
  });

  it('clears the log through the model', async () => {
    const calls: string[] = [];
    const { button } = await render(LOG, { ...noActions, clearLog: () => calls.push('clearLog') });
    await act(async () => button('Clear the events').props.onClick({}));
    expect(calls).toEqual(['clearLog']);
  });
});
