import { MemoryStorage, type KeyValueStorage } from '../../kit/accountStore';
import { makeDraft } from '../../kit/accountProfile';
import { makeEditorRig, type EditorRig } from '../testing/editorRig';

const A = '1171@127.0.0.1';
const B = '1172@127.0.0.1';

const two = () => makeEditorRig({ profiles: [{ label: 'Alice (1171)', user: '1171' }, { label: 'Bob (1172)', user: '1172' }] });
const idOf = (rig: EditorRig, user: string) => rig.store.profiles.find((p) => p.user === user)!.id;
/** Switches a profile on and lets its registration finish. */
async function switchOn(rig: EditorRig, id: string) {
  await rig.model.setRegister(true, id);
  await rig.advance(0);
  await rig.advance(300);
}
const lines = (rig: EditorRig) => rig.view().log.map((e) => e.text);

describe('the register switch of a profile', () => {
  it('registers a profile switched on: saved as on, a phone made, Online once the registrar answers', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    expect(rig.model.registration(id)).toEqual({ kind: 'idle' });
    await rig.model.setRegister(true, id);
    await rig.advance(0);
    expect(rig.store.isSwitchedOn(id)).toBe(true);
    await rig.advance(300);
    expect(rig.model.registration(id)).toEqual({ kind: 'registered', expires: 3599 });
    expect(rig.view().accounts.map((a) => [a.id, a.label])).toEqual([[A, 'Alice (1171)']]);
    expect(lines(rig)).toContain('registering 1171@127.0.0.1:5070 over UDP');
  });

  it('shows a profile whose phone is not made yet as registering', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await rig.model.setRegister(true, id);
    expect(rig.model.registration(id)).toEqual({ kind: 'registering' });
  });

  it('unregisters a profile switched off: saved as off, its phone gone, the line logged', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await switchOn(rig, id);
    await rig.model.setRegister(false, id);
    await rig.advance(0);
    expect(rig.store.isSwitchedOn(id)).toBe(false);
    expect(rig.model.registration(id)).toEqual({ kind: 'idle' });
    expect(rig.view().accounts).toEqual([]);
    expect(lines(rig).at(-1)).toBe('unregistering 1171@127.0.0.1');
  });

  it('keeps the other profiles registered when one is switched off', async () => {
    const rig = await two();
    await rig.model.setRegister(true, idOf(rig, '1171'));
    await switchOn(rig, idOf(rig, '1172'));
    await rig.model.setRegister(false, idOf(rig, '1171'));
    await rig.advance(0);
    expect(rig.view().accounts.map((a) => a.id)).toEqual([B]);
  });

  it('does not switch off a profile whose account has a call, and says so in a toast', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await switchOn(rig, id);
    rig.model.actions.setTarget('1003');
    rig.model.actions.call(false);
    await rig.advance(0);
    await rig.model.setRegister(false, id);
    await rig.advance(0);
    expect(rig.store.isSwitchedOn(id)).toBe(true);
    expect(rig.view().accounts.map((a) => a.id)).toEqual([A]);
    expect(rig.view().toast).toEqual({ key: 'accountEditorRegisterBusy', args: [], symbol: 'phone.fill' });
  });

  it('refuses to switch on a profile that duplicates an earlier one, with a toast', async () => {
    const storage = new MemoryStorage();
    const stored = (id: string, label: string) => ({ id, label, user: '1171', domain: '127.0.0.1', port: 5070, transport: 'udp', register: false });
    await storage.setItem('accountProfiles', JSON.stringify([stored('AAAAAAAA-0000-4000-8000-000000000001', 'First'), stored('AAAAAAAA-0000-4000-8000-000000000002', 'Second')]));
    await storage.setItem('didMigrateLegacyAccount', 'true');
    await storage.setItem('didMigrateRegisterSwitch', 'true');
    const rig = await makeEditorRig({ storage });
    await rig.model.setRegister(true, 'AAAAAAAA-0000-4000-8000-000000000002');
    expect(rig.store.isSwitchedOn('AAAAAAAA-0000-4000-8000-000000000002')).toBe(false);
    expect(rig.view().toast).toEqual({ key: 'accountDuplicateRefused', args: [], symbol: 'exclamationmark.triangle.fill' });
  });

  it('ignores an unknown profile id', async () => {
    const rig = await two();
    await rig.model.setRegister(true, 'NOPE');
    expect(rig.view().accounts).toEqual([]);
    expect(rig.model.registration('NOPE')).toEqual({ kind: 'idle' });
  });

  it('is refused for every profile in a session launched with account flags', async () => {
    const rig = await makeEditorRig({ launchArgs: ['--user', '1001', '--password', 'pw', '--server', '127.0.0.1'] });
    const store = rig.model.accountStore;
    const id = store.profiles[0].id;
    expect(rig.model.canModifyProfile(id)).toBe(false);
    const before = store.isSwitchedOn(id);
    await rig.model.setRegister(!before, id);
    expect(store.isSwitchedOn(id)).toBe(before);
  });
});

describe('saving a profile', () => {
  it('saves a new profile switched off, with its password in the secret store and nothing registered', async () => {
    const rig = await two();
    const result = await rig.model.saveProfile(makeDraft({ label: 'Spare', user: ' 1173 ', password: 's3cret', domain: '127.0.0.1', portText: '5070', transport: 'tcp', outboundProxyText: 'proxy:5080' }));
    expect(result).toMatchObject({ ok: true, profile: { label: 'Spare', user: '1173', domain: '127.0.0.1', port: 5070, transport: 'tcp', outboundProxy: 'proxy:5080', register: false } });
    const saved = rig.store.profiles.at(-1)!;
    expect(saved.user).toBe('1173');
    expect(await rig.secrets.load(saved.id)).toBe('s3cret');
    expect(rig.view().accounts).toEqual([]);
  });

  it('reports every invalid field, in the order user, domain, port, and saves nothing', async () => {
    const rig = await two();
    const result = await rig.model.saveProfile(makeDraft({ user: ' ', domain: '', portText: '70000' }));
    expect(result).toEqual({ ok: false, error: { kind: 'invalid', errors: ['emptyUser', 'emptyDomain', 'invalidPort'] } });
    expect(rig.store.profiles).toHaveLength(2);
  });

  it('refuses a second profile of the same user and server with a toast', async () => {
    const rig = await two();
    const result = await rig.model.saveProfile(makeDraft({ user: '1171', domain: '127.0.0.1' }));
    expect(result).toEqual({ ok: false, error: { kind: 'refused', reason: 'duplicateAccount' } });
    expect(rig.view().toast).toEqual({ key: 'accountDuplicateRefused', args: [], symbol: 'exclamationmark.triangle.fill' });
    expect(rig.store.profiles).toHaveLength(2);
  });

  it('keeps the saved password when the draft has none', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await rig.model.saveProfile(makeDraft({ id, label: 'Alice', user: '1171', domain: '127.0.0.1', portText: '5070' }));
    expect(await rig.secrets.load(id)).toBe('pw');
    expect(rig.store.profiles[0].label).toBe('Alice');
  });

  it('registers a switched-on profile again with what was saved', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await switchOn(rig, id);
    const result = await rig.model.saveProfile(makeDraft({ id, label: 'Alice', user: '1171', domain: '127.0.0.1', portText: '5071', transport: 'tcp', register: true }));
    expect(result.ok).toBe(true);
    await rig.advance(0);
    await rig.advance(300);
    expect(lines(rig).slice(-3)).toEqual([
      'unregistering 1171@127.0.0.1',
      'registering 1171@127.0.0.1:5071 over TCP',
      '1171: registered, expires in 3599 s',
    ]);
    expect(rig.view().accounts.map((a) => [a.label, a.port])).toEqual([['Alice', 5071]]);
  });

  it('does not touch a profile whose account has a call', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await switchOn(rig, id);
    rig.model.actions.setTarget('1003');
    rig.model.actions.call(false);
    await rig.advance(0);
    const result = await rig.model.saveProfile(makeDraft({ id, label: 'Changed', user: '1171', domain: '127.0.0.1', register: true }));
    expect(result).toEqual({ ok: false, error: { kind: 'refused', reason: 'callInProgress' } });
    expect(rig.store.profiles[0].label).toBe('Alice (1171)');
  });

  it('refuses every save in a session launched with account flags', async () => {
    const rig = await makeEditorRig({ launchArgs: ['--user', '1001', '--password', 'pw', '--server', '127.0.0.1'] });
    const result = await rig.model.saveProfile(makeDraft({ user: '9', domain: 'x' }));
    expect(result).toEqual({ ok: false, error: { kind: 'refused', reason: 'ephemeralCLISession' } });
  });

  it('tells a storage failure: a storage error, a warning line', async () => {
    let broken = false;
    const base = new MemoryStorage();
    const storage: KeyValueStorage = {
      getItem: (k) => base.getItem(k),
      removeItem: (k) => base.removeItem(k),
      setItem: async (k, v) => {
        if (broken) throw new Error('disk full');
        await base.setItem(k, v);
      },
    };
    const rig = await makeEditorRig({ storage });
    broken = true;
    const result = await rig.model.saveProfile(makeDraft({ user: '1', domain: 'd' }));
    expect(result).toEqual({ ok: false, error: { kind: 'storage' } });
    expect(rig.view().log.at(-1)).toMatchObject({ kind: 'warning', text: 'account save failed: disk full' });
  });
});

describe('deleting a profile', () => {
  it('removes the profile and its saved password', async () => {
    const rig = await two();
    const id = idOf(rig, '1172');
    await rig.model.deleteProfile(id);
    expect(rig.store.profiles.map((p) => p.user)).toEqual(['1171']);
    expect(await rig.secrets.load(id)).toBeNull();
  });

  it('unregisters a switched-on profile first', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await switchOn(rig, id);
    await rig.model.deleteProfile(id);
    await rig.advance(0);
    expect(rig.view().accounts).toEqual([]);
    expect(lines(rig).at(-1)).toBe('unregistering 1171@127.0.0.1');
  });

  it('keeps a profile whose account has a call', async () => {
    const rig = await two();
    const id = idOf(rig, '1171');
    await switchOn(rig, id);
    rig.model.actions.setTarget('1003');
    rig.model.actions.call(false);
    await rig.advance(0);
    await rig.model.deleteProfile(id);
    expect(rig.store.profiles).toHaveLength(2);
  });

  it('forgets the dialer account when its profile goes', async () => {
    const rig = await two();
    await rig.model.setRegister(true, idOf(rig, '1171'));
    await switchOn(rig, idOf(rig, '1172'));
    rig.model.actions.setDialFrom(B);
    await rig.model.deleteProfile(idOf(rig, '1172'));
    await rig.advance(0);
    expect(rig.model.dialFromKey).toBeUndefined();
  });
});

describe('the saved password', () => {
  it('is read by profile id, empty when none was saved', async () => {
    const rig = await two();
    expect(await rig.model.loadPassword(idOf(rig, '1171'))).toBe('pw');
    expect(await rig.model.loadPassword('NOPE')).toBe('');
  });

  it('fills the sign-in form from a profile, its password following the read', async () => {
    const rig = await makeEditorRig({ profiles: [{ user: '1171', password: 'a' }, { user: '1172', password: 'b', portText: '5071', transport: 'tcp', outboundProxyText: 'p:1' }] });
    rig.model.fillForm(idOf(rig, '1172'));
    expect([rig.model.user, rig.model.server, rig.model.portText, rig.model.tcp, rig.model.outboundProxy, rig.model.password]).toEqual(['1172', '127.0.0.1', '5071', true, 'p:1', '']);
    expect(rig.model.canRegister).toBe(false);
    await rig.advance(0);
    expect(rig.model.password).toBe('b');
    expect(rig.model.canRegister).toBe(true);
  });

  it('is not put into the form when the form moved to another profile meanwhile', async () => {
    const rig = await makeEditorRig({ profiles: [{ user: '1171', password: 'a' }, { user: '1172', password: 'b' }] });
    rig.model.fillForm(idOf(rig, '1171'));
    rig.model.fillForm(idOf(rig, '1172'));
    await rig.advance(0);
    expect(rig.model.password).toBe('b');
  });

  it('leaves the form alone for a session launched with account flags', async () => {
    const rig = await makeEditorRig({ launchArgs: ['--user', '1001', '--password', 'pw', '--server', 'x.example'] });
    rig.model.fillForm(rig.model.accountStore.profiles[0].id);
    expect(rig.model.server).toBe('x.example');
  });
});

describe('registering the sign-in form', () => {
  it('saves the form as a profile switched on and registers it', async () => {
    const rig = await makeEditorRig({ synthetic: false });
    Object.assign(rig.model, { user: ' 2001 ', password: 'pw2', server: '127.0.0.1', portText: '5070', tcp: true, outboundProxy: '' });
    await rig.model.register();
    await rig.advance(0);
    await rig.advance(300);
    const [saved] = rig.store.profiles;
    expect(saved).toMatchObject({ user: '2001', register: true, transport: 'tcp' });
    expect(await rig.secrets.load(saved.id)).toBe('pw2');
    expect(rig.view().accounts.map((a) => [a.id, a.registration.kind])).toEqual([['2001@127.0.0.1', 'registered']]);
  });

  it('registers without saving a profile when launched with --synthetic: saved profiles keep what they were', async () => {
    const rig = await makeEditorRig();
    Object.assign(rig.model, { user: '2001', password: 'x', server: '127.0.0.1', portText: '5070' });
    await rig.model.register();
    await rig.advance(0);
    expect(rig.store.profiles).toEqual([]);
    expect(rig.view().accounts.map((a) => a.id)).toEqual(['2001@127.0.0.1']);
  });

  it('does nothing while the form is incomplete', async () => {
    const rig = await makeEditorRig();
    await rig.model.register();
    expect(rig.store.profiles).toEqual([]);
  });

  it('reuses the profile of the same user and server and keeps its label', async () => {
    const rig = await makeEditorRig({ synthetic: false, profiles: [{ label: 'Alice (1171)', user: '1171' }, { label: 'Bob (1172)', user: '1172' }] });
    Object.assign(rig.model, { user: '1171', password: 'new', server: '127.0.0.1', portText: '5070' });
    await rig.model.register();
    await rig.advance(0);
    expect(rig.store.profiles.map((p) => [p.label, p.register])).toEqual([['Alice (1171)', true], ['Bob (1172)', false]]);
  });
});

describe('what the account editor shows', () => {
  it('is absent until the sheet is opened, and gone once it is closed', async () => {
    const rig = await two();
    expect(rig.view().accountEditor).toBeUndefined();
    rig.model.actions.openAccountEditor();
    expect(rig.view().accountEditor).toBeDefined();
    rig.model.actions.closeAccountEditor();
    expect(rig.view().accountEditor).toBeUndefined();
  });

  it('lists each profile with its subtitle, switch, registration and whether it can be changed', async () => {
    const rig = await two();
    await switchOn(rig, idOf(rig, '1171'));
    rig.model.actions.openAccountEditor();
    expect(rig.view().accountEditor).toEqual({
      ephemeral: false,
      profiles: [
        { id: idOf(rig, '1171'), label: 'Alice (1171)', subtitle: '1171@127.0.0.1:5070 · UDP', on: true, registration: { kind: 'registered', expires: 3599 }, busy: false, canModify: true, profile: rig.store.profiles[0] },
        { id: idOf(rig, '1172'), label: 'Bob (1172)', subtitle: '1172@127.0.0.1:5070 · UDP', on: false, registration: { kind: 'idle' }, busy: false, canModify: true, profile: rig.store.profiles[1] },
      ],
    });
  });

  it('marks the profile of an account in a call busy and fixed', async () => {
    const rig = await two();
    await switchOn(rig, idOf(rig, '1171'));
    rig.model.actions.setTarget('1003');
    rig.model.actions.call(false);
    await rig.advance(0);
    rig.model.actions.openAccountEditor();
    expect(rig.view().accountEditor?.profiles[0]).toMatchObject({ busy: true, canModify: false });
  });

  it('says a session launched with account flags is fixed', async () => {
    const rig = await makeEditorRig({ launchArgs: ['--user', '1001', '--password', 'pw', '--server', '127.0.0.1'] });
    rig.model.actions.openAccountEditor();
    expect(rig.view().accountEditor).toMatchObject({ ephemeral: true });
    expect(rig.view().accountEditor?.profiles.every((p) => !p.canModify)).toBe(true);
  });

  it('hands the save, switch, delete and password read of the model to the buttons', async () => {
    const rig = await two();
    const id = idOf(rig, '1172');
    expect(await rig.model.actions.loadPassword(id)).toBe('pw');
    rig.model.actions.setRegister(id, true);
    await rig.advance(0);
    expect(rig.store.isSwitchedOn(id)).toBe(true);
    expect((await rig.model.actions.saveProfile(makeDraft({ user: '', domain: '' }))).ok).toBe(false);
    await rig.model.actions.deleteProfile(id);
    expect(rig.store.profiles.map((p) => p.user)).toEqual(['1171']);
  });
});
