import { createElement } from 'react';
import type { Actions, ViewState } from '../../view/state';
import { makeRig } from '../testing/rig';
import { usePhoneModel } from '../usePhoneModel';

// @types/react-dom is not a dependency of the sample; only this one function is used.
// eslint-disable-next-line @typescript-eslint/no-require-imports -- @types/react-dom is not installed
const { renderToStaticMarkup } = require('react-dom/server') as { renderToStaticMarkup(element: unknown): string };

describe('usePhoneModel', () => {
  it('gives a component the view state of its model and the model actions', async () => {
    const rig = await makeRig();
    await rig.advance(300);
    let seen: { state: ViewState; actions: Actions } | undefined;
    const Probe = () => {
      seen = usePhoneModel(rig.model);
      return createElement('i', null, String(seen.state.isRegistered));
    };
    expect(renderToStaticMarkup(createElement(Probe))).toBe('<i>true</i>');
    expect(seen?.state).toEqual(rig.view());
    expect(seen?.actions).toBe(rig.model.actions);
  });
});
