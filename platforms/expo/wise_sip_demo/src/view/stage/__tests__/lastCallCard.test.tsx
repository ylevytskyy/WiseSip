import * as Clipboard from 'expo-clipboard';
import { act } from 'react';
import { createRoot } from 'test-renderer';
import { dark } from '../../../design/palette';
import { ThemeProvider } from '../../../design/theme';
import { startWebApp } from '../../../model/web';
import { toViewState } from '../../../model/viewState';
import type { CallOutcome, RecentView, ViewState } from '../../state';
import { StageCentre } from '../AudioCallView';

// The system clipboard is the boundary: the test reads what was put there.
jest.mock('expo-clipboard', () => ({ setStringAsync: jest.fn(async () => true) }));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** The simulated phone registered as 1001 and idle, with no call yet. */
async function idle(): Promise<ViewState> {
  const app = await startWebApp('?accounts=1001:test1001&clock=2026-01-01T07:05:13&script=wait=3');
  await app.scriptDone;
  return toViewState(app.model);
}

const record = (outcome: CallOutcome, id = 1): RecentView =>
  ({ id, peer: 'sip:1003@127.0.0.1', direction: 'outgoing', video: true, time: '07:05:20', outcome });

async function render(state: ViewState) {
  const root = createRoot();
  await act(async () => root.render(<ThemeProvider mode="dark"><StageCentre state={state} /></ThemeProvider>));
  const cards = () => root.container.queryAll((i) => i.props.testID === 'last-call');
  const text = () => cards().flatMap((n) => n.queryAll(() => true)).flatMap((i) => [i.props.children].flat()).filter((c): c is string => typeof c === 'string');
  return { cards, text };
}

describe('the last-call card under the idle hero (Swift LastCallCard)', () => {
  it.each<[string, CallOutcome, string, string]>([
    ['answered', { kind: 'answered', seconds: 42 }, 'Call ended', 'Lasted 0:42'],
    ['missed', { kind: 'missed' }, 'Missed call', 'The caller hung up before you answered'],
    ['declined', { kind: 'declined' }, 'Call declined', 'You declined this call'],
    ['cancelled', { kind: 'cancelled' }, 'Call cancelled', 'You hung up before an answer'],
    ['failed', { kind: 'failed', why: '486 Busy Here' }, 'Call failed', '486 Busy Here'],
  ])('tells a %s last call with its title, the peer and the line under it', async (_name, outcome, title, line) => {
    const s = await idle();
    const { cards, text } = await render({ ...s, recents: { records: [record(outcome, 2), record({ kind: 'failed', why: 'older call' }, 1)], missedCount: 0 } });
    expect(cards()).toHaveLength(1);
    expect(text()).toEqual(expect.arrayContaining([title, '1003', line]));
  });

  it('draws a missed call in red and a declined one in amber', async () => {
    const s = await idle();
    const titleColour = async (outcome: CallOutcome, title: string) => {
      const root = createRoot();
      await act(async () => root.render(<ThemeProvider mode="dark"><StageCentre state={{ ...s, recents: { records: [record(outcome)], missedCount: 0 } }} /></ThemeProvider>));
      const [node] = root.container.queryAll((i) => i.type === 'Text' && i.props.children === title);
      return JSON.stringify(node.props.style);
    };
    expect(await titleColour({ kind: 'missed' }, 'Missed call')).toContain(dark.red);
    expect(await titleColour({ kind: 'declined' }, 'Call declined')).toContain(dark.amber);
  });

  it('offers the report of an answered last call and shows it as a table of counters', async () => {
    const s = await idle();
    const state = { ...s, recents: { records: [record({ kind: 'answered', seconds: 2 })], missedCount: 0 }, call: { ...s.call, lastReport: 'ENDED reason=local-bye duration=2.0 rtp_received=101' } };
    const root = createRoot();
    await act(async () => root.render(<ThemeProvider mode="dark"><StageCentre state={state} /></ThemeProvider>));
    const report = () => root.container.queryAll((i) => i.props.testID === 'call-report');
    const strings = () => report().flatMap((n) => n.queryAll(() => true)).flatMap((i) => [i.props.children].flat()).filter((c): c is string => typeof c === 'string');
    expect(report()).toHaveLength(0);
    await act(async () => root.container.queryAll((i) => i.props.accessibilityLabel === 'Report' && i.props.onClick)[0].props.onClick({}));
    expect(report()).toHaveLength(1);
    expect(strings()).toEqual(['Call report', 'Copy', 'reason', 'local-bye', 'duration', '2.0', 'rtp received', '101']);
    await act(async () => root.container.queryAll((i) => i.props.accessibilityLabel === 'Copy' && i.props.onClick)[0].props.onClick({}));
    expect(Clipboard.setStringAsync).toHaveBeenCalledWith('ENDED reason=local-bye duration=2.0 rtp_received=101');
    await act(async () => root.container.queryAll((i) => i.props.accessibilityLabel === 'Report' && i.props.onClick)[0].props.onClick({}));
    expect(report()).toHaveLength(0);
  });

  it('offers no report for a call that was not answered, nor when the Core gave none', async () => {
    const s = await idle();
    const missed = { ...s, recents: { records: [record({ kind: 'missed' })], missedCount: 1 }, call: { ...s.call, lastReport: 'ENDED duration=2.0' } };
    const noLine = { ...s, recents: { records: [record({ kind: 'answered', seconds: 2 })], missedCount: 0 } };
    for (const state of [missed, noLine]) {
      const root = createRoot();
      await act(async () => root.render(<ThemeProvider mode="dark"><StageCentre state={state} /></ThemeProvider>));
      expect(root.container.queryAll((i) => i.props.accessibilityLabel === 'Report' && i.props.onClick)).toHaveLength(0);
    }
  });

  it('shows no card before the first call', async () => {
    const { cards } = await render(await idle());
    expect(cards()).toHaveLength(0);
  });
});
