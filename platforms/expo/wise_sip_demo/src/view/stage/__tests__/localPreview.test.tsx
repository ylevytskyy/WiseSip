import { act } from 'react';
import { createRoot } from 'test-renderer';
import { ThemeProvider } from '../../../design/theme';
import { toViewState } from '../../../model/viewState';
import { startWebApp } from '../../../model/web';
import { LocalPreview } from '../LocalPreview';

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

describe('the You tile', () => {
  it('draws its test-pattern glyph with the symbol the keypad button uses, which renders on iOS', async () => {
    const app = await startWebApp('?accounts=1001:test1001&script=wait=3,call=1003,wait-calls=1,wait=2&clock=2026-01-01T07:05:13');
    await app.scriptDone;
    const call = toViewState(app.model).call;
    expect(call.syntheticCall).toBe(true);
    const root = createRoot();
    await act(async () => {
      root.render(<ThemeProvider mode="dark"><LocalPreview call={call} /></ThemeProvider>);
    });
    const names = root.container.queryAll((i) => typeof i.props.name === 'string').map((i) => i.props.name);
    expect(names).toContain('circle.grid.3x3.fill');
    expect(names).not.toContain('square.grid.3x3.fill');
  });
});
