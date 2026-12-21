import { makeEditorRig } from '../testing/editorRig';

/** The sign-in form shown while nothing is registered (Swift SignInCard), driven through the views' actions. */
describe('the sign-in form', () => {
  it('registers the account typed into the form when Register is pressed', async () => {
    const rig = await makeEditorRig({ synthetic: false });
    const actions = rig.model.actions;
    actions.setSignIn({ user: '1001', password: 'test1001', server: '127.0.0.1', portText: '5070' });
    expect(rig.view().signIn).toMatchObject({ user: '1001', password: 'test1001', server: '127.0.0.1', portText: '5070', canRegister: true });
    actions.register();
    await rig.advance(0);
    await rig.advance(300);
    expect(rig.view().isRegistered).toBe(true);
    expect(rig.view().accounts.map((a) => [a.user, a.domain, a.port, a.registration.kind])).toEqual([['1001', '127.0.0.1', 5070, 'registered']]);
  });

  it('tells the views about every edit of the form, the transport included', async () => {
    const rig = await makeEditorRig({ synthetic: false });
    let told = 0;
    rig.model.subscribe(() => { told += 1; });
    rig.model.actions.setSignIn({ user: '1001' });
    rig.model.actions.setSignIn({ tcp: true });
    expect(told).toBe(2);
    expect(rig.view().signIn).toMatchObject({ user: '1001', tcp: true });
  });

  it('shows the registrar refusal under the form and stays signed out', async () => {
    const rig = await makeEditorRig({ synthetic: false, registrar: () => ({ status: 403, reason: 'Forbidden' }) });
    rig.model.actions.setSignIn({ user: '1001', password: 'wrong', server: '127.0.0.1', portText: '5070' });
    rig.model.actions.register();
    await rig.advance(0);
    await rig.advance(300);
    expect(rig.view().isRegistered).toBe(false);
    expect(rig.view().signIn.failure).toBe('Forbidden (403)');
    expect(rig.view().signIn.busy).toBe(false);
  });

  it('offers the saved profiles, says none is switched on, and fills the form from the one picked', async () => {
    const rig = await makeEditorRig({ synthetic: false, profiles: [{ label: 'Alice (1171)', user: '1171' }, { label: 'Bob (1172)', user: '1172', password: 'bobpw' }] });
    const bob = rig.store.profiles.find((p) => p.user === '1172')!.id;
    expect(rig.view().signIn.profiles.map((p) => p.label)).toEqual(['Alice (1171)', 'Bob (1172)']);
    expect(rig.view().signIn.noneOn).toBe(true);
    rig.model.actions.selectSignInProfile(bob);
    await rig.advance(0);
    expect(rig.view().signIn).toMatchObject({ user: '1172', server: '127.0.0.1', portText: '5070', password: 'bobpw', selectedProfileId: bob });
  });

  it('cancels a registration that is still connecting', async () => {
    const rig = await makeEditorRig({ synthetic: false });
    rig.model.actions.setSignIn({ user: '1001', password: 'test1001', server: '127.0.0.1', portText: '5070' });
    rig.model.actions.register();
    await rig.advance(0);
    rig.model.actions.cancelRegister();
    await rig.advance(300);
    expect(rig.view().signIn.busy).toBe(false);
    expect(rig.view().isRegistered).toBe(false);
    expect(rig.view().accounts).toEqual([]);
  });
});
