import { makeEditorRig } from '../testing/editorRig';

describe('the events log (Swift PhoneModel.clearLog)', () => {
  it('empties the log on Clear and tells the views', async () => {
    const rig = await makeEditorRig({ synthetic: false });
    expect(rig.view().log.length).toBeGreaterThan(0);
    let told = 0;
    rig.model.subscribe(() => { told += 1; });
    rig.model.actions.clearLog();
    expect(rig.view().log).toEqual([]);
    expect(told).toBe(1);
  });
});
