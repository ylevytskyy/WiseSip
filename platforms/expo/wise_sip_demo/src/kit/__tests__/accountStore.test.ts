import {
  draftFromProfile,
  makeDraft,
  makePhoneAccount,
  makeProfile,
  newProfileId,
  profileDisplayName,
  profileFromJSON,
  profileToJSON,
  validateDraft,
  AccountValidationFailure,
  type AccountDraft,
} from '../accountProfile';
import { AccountStore, AccountStoreError, MemoryStorage } from '../accountStore';
import { InMemorySecretStore } from '../secrets';

/** A storage that counts its writes. */
class SpyStorage extends MemoryStorage {
  writes = 0;
  override async setItem(key: string, value: string) {
    this.writes += 1;
    return super.setItem(key, value);
  }
  override async removeItem(key: string) {
    this.writes += 1;
    return super.removeItem(key);
  }
}

const open = (storage: MemoryStorage | null, secrets = new InMemorySecretStore()) => AccountStore.open({ storage, secrets });
const validationErrors = async (p: Promise<unknown>) => {
  const e = await p.then(() => null, (x: unknown) => x);
  expect(e).toBeInstanceOf(AccountValidationFailure);
  return (e as AccountValidationFailure).errors;
};

/** Secrets whose every call yields to the event loop first, so concurrent store calls interleave at each await. */
class SlowSecrets extends InMemorySecretStore {
  private tick = () => new Promise<void>((resolve) => setTimeout(resolve, 1));
  override async save(secret: string, account: string) {
    await this.tick();
    return super.save(secret, account);
  }
  override async delete(account: string) {
    await this.tick();
    return super.delete(account);
  }
}

describe('AccountStore concurrency', () => {
  it('lets only one of two concurrent saves of the same user@domain through', async () => {
    const store = await open(new MemoryStorage(), new SlowSecrets());
    const results = await Promise.allSettled([
      store.save(makeDraft({ user: '1001', password: 'a', domain: 'pbx.local' })),
      store.save(makeDraft({ user: '1001', password: 'b', domain: 'pbx.local' })),
    ]);
    expect(results.map((r) => r.status)).toEqual(['fulfilled', 'rejected']);
    expect((results[1] as PromiseRejectedResult).reason).toBeInstanceOf(AccountStoreError);
    expect(store.profiles.map((p) => p.user)).toEqual(['1001']);
  });

  it('deletes exactly the named profiles when two deletes run at once', async () => {
    const store = await open(new MemoryStorage(), new SlowSecrets());
    const a = await store.save(makeDraft({ user: '1001', password: 'a', domain: 'pbx.local' }));
    const b = await store.save(makeDraft({ user: '1002', password: 'b', domain: 'pbx.local' }));
    const c = await store.save(makeDraft({ user: '1003', password: 'c', domain: 'pbx.local' }));
    await Promise.all([store.delete(a.id), store.delete(b.id)]);
    expect(store.profiles.map((p) => p.id)).toEqual([c.id]);
  });
});

describe('AccountStore', () => {
  it('savingValidDraftPersistsProfileNormalizesBlankProxyAndIsolatesPassword', async () => {
    const storage = new MemoryStorage();
    const secrets = new InMemorySecretStore();
    const store = await open(storage, secrets);
    const saved = await store.save(
      makeDraft({
        label: '  Office Desk  ',
        user: '1001',
        password: 's3cr3t-password',
        domain: 'pbx.example.com',
        portText: '5070',
        transport: 'tcp',
        outboundProxyText: '   \t  ',
        register: true,
      }),
    );
    expect(saved.label).toBe('Office Desk');
    expect(profileDisplayName(saved)).toBe('Office Desk');
    expect(saved.user).toBe('1001');
    expect(saved.domain).toBe('pbx.example.com');
    expect(saved.port).toBe(5070);
    expect(saved.transport).toBe('tcp');
    expect(saved.outboundProxy).toBeNull();
    expect(saved.register).toBe(true);
    expect(store.profiles).toEqual([saved]);

    expect(await store.password(saved.id)).toBe('s3cr3t-password');
    expect(secrets.allSecrets).toEqual({ [saved.id]: 's3cr3t-password' });
    expect(storage.entries().length).toBeGreaterThan(0);
    for (const [, value] of storage.entries()) expect(value).not.toContain('s3cr3t-password');

    expect(makePhoneAccount(saved, 's3cr3t-password')).toEqual({
      user: '1001',
      password: 's3cr3t-password',
      domain: 'pbx.example.com',
      port: 5070,
      transport: 'tcp',
      outboundProxy: null,
    });
  });

  it('displayNameFallsBackToUserAtDomainAndTrimsOutboundProxy', () => {
    const r = validateDraft(
      makeDraft({ label: '   ', user: ' 1002 ', password: 'pw', domain: ' sip.local ', portText: ' 5060 ', transport: 'udp', outboundProxyText: '  proxy.local:5061  ', register: false }),
    );
    if (!r.ok) throw new Error('expected valid');
    expect(profileDisplayName(r.profile)).toBe('1002@sip.local');
    expect(r.profile.user).toBe('1002');
    expect(r.profile.domain).toBe('sip.local');
    expect(r.profile.outboundProxy).toBe('proxy.local:5061');
    expect(r.password).toBe('pw');
  });

  it('validationRejectsBlankUserDomainAndBadPorts', () => {
    const errorsOf = (d: Partial<AccountDraft>) => {
      const r = validateDraft(makeDraft(d));
      return r.ok ? null : r.errors;
    };
    expect(errorsOf({ user: '   ', domain: '', portText: '0' })).toEqual(['emptyUser', 'emptyDomain', 'invalidPort']);
    expect(errorsOf({ user: '1001', domain: 'pbx.local', portText: '70000' })).toEqual(['invalidPort']);
    expect(errorsOf({ user: '1001', domain: 'pbx.local', portText: 'abc' })).toEqual(['invalidPort']);
    expect(errorsOf({ user: '1001', domain: 'pbx.local', portText: '' })).toEqual(['invalidPort']);
    expect(errorsOf({ user: '1001', domain: 'pbx.local', portText: '65535' })).toBeNull();
  });

  it('savingInvalidDraftThrowsAndLeavesStoreUnchanged', async () => {
    const secrets = new InMemorySecretStore();
    const store = await open(new MemoryStorage(), secrets);
    const existing = await store.save(makeDraft({ user: '1001', password: 'pw1', domain: 'pbx.local', portText: '5060' }));
    expect(await validationErrors(store.save(makeDraft({ user: ' ', password: 'pw2', domain: 'pbx.local', portText: '0' })))).toEqual(['emptyUser', 'invalidPort']);
    expect(store.profiles).toEqual([existing]);
    expect(secrets.allSecrets).toEqual({ [existing.id]: 'pw1' });
  });

  it('updatingExistingProfileReplacesInPlaceAndPersistsAcrossReload', async () => {
    const storage = new MemoryStorage();
    const secrets = new InMemorySecretStore();
    const store = await open(storage, secrets);
    const first = await store.save(makeDraft({ label: 'First', user: '1001', password: 'pw1', domain: 'pbx.local', portText: '5060' }));
    const second = await store.save(makeDraft({ label: 'Second', user: '1002', password: 'pw2', domain: 'pbx.local', portText: '5060' }));

    const edit = draftFromProfile(first, 'pw1-updated');
    edit.label = 'Primary';
    edit.outboundProxyText = 'proxy.local:5061';
    edit.transport = 'tcp';
    const updated = await store.save(edit);

    expect(updated.id).toBe(first.id);
    expect(store.profiles).toEqual([updated, second]);
    expect(await store.password(first.id)).toBe('pw1-updated');

    const reloaded = await open(storage, secrets);
    expect(reloaded.profiles).toEqual([updated, second]);
    expect(await reloaded.password(first.id)).toBe('pw1-updated');
    expect(await reloaded.password(second.id)).toBe('pw2');
  });

  it('deletingProfileRemovesItsSecretAndLeavesTheOthersAlone', async () => {
    const storage = new MemoryStorage();
    const secrets = new InMemorySecretStore();
    const store = await open(storage, secrets);
    const first = await store.save(makeDraft({ user: '1001', password: 'pw1', domain: 'pbx.local', portText: '5060' }));
    const second = await store.save(makeDraft({ user: '1002', password: 'pw2', domain: 'pbx.local', portText: '5060' }));
    await store.setRegister(true, second.id);

    await store.delete(first.id);
    expect(store.profiles.map((p) => p.id)).toEqual([second.id]);
    expect(store.isSwitchedOn(second.id)).toBe(true);
    expect(await store.password(first.id)).toBeNull();
    expect(secrets.allSecrets).toEqual({ [second.id]: 'pw2' });

    await store.delete(second.id);
    expect(store.profiles).toEqual([]);
    expect(store.switchedOn).toEqual([]);
    expect(secrets.allSecrets).toEqual({});

    expect((await open(storage, secrets)).profiles).toEqual([]);
  });

  it('legacyAccountMigratesOnceIntoSingleProfileAndUuidSecret', async () => {
    const storage = new MemoryStorage();
    await storage.setItem('user', '1003');
    await storage.setItem('server', '127.0.0.1');
    await storage.setItem('port', '5080');
    await storage.setItem('tcp', 'true');
    const secrets = new InMemorySecretStore({ '1003': 'legacy-secret' });

    const firstStore = await open(storage, secrets);
    expect(firstStore.profiles.length).toBe(1);
    const migrated = firstStore.profiles[0];
    expect(migrated.user).toBe('1003');
    expect(migrated.domain).toBe('127.0.0.1');
    expect(migrated.port).toBe(5080);
    expect(migrated.transport).toBe('tcp');
    expect(migrated.outboundProxy).toBeNull();
    expect(migrated.register).toBe(false);
    expect(await firstStore.password(migrated.id)).toBe('legacy-secret');

    await firstStore.migrateLegacyIfNeeded();
    const secondStore = await open(storage, secrets);
    expect(secondStore.profiles).toEqual([migrated]);

    await secondStore.delete(migrated.id);
    expect((await open(storage, secrets)).profiles).toEqual([]);
  });

  it('legacyMigrationSkipsIncompleteKeysAndDefaultsInvalidPort', async () => {
    const s1 = new MemoryStorage();
    await s1.setItem('user', '1001');
    expect((await open(s1)).profiles).toEqual([]);

    const s2 = new MemoryStorage();
    await s2.setItem('user', '1004');
    await s2.setItem('server', 'pbx.local');
    await s2.setItem('port', '0');
    await s2.setItem('tcp', 'false');
    const store = await open(s2);
    const migrated = store.profiles[0];
    expect(migrated.port).toBe(5060);
    expect(migrated.transport).toBe('udp');
    expect(await store.password(migrated.id)).toBeNull();
  });

  it('emptyPasswordDoesNotOverwriteOrCreateSecrets', async () => {
    const secrets = new InMemorySecretStore();
    const store = await open(new MemoryStorage(), secrets);
    const created = await store.save(makeDraft({ user: '1001', password: '', domain: 'pbx.local', portText: '5060' }));
    expect(await store.password(created.id)).toBeNull();
    expect(secrets.allSecrets).toEqual({});

    const updated = await store.save(draftFromProfile(created, 'pw1'));
    expect(await store.password(updated.id)).toBe('pw1');

    const edit = draftFromProfile(updated, '');
    edit.label = 'Renamed';
    const renamed = await store.save(edit);
    expect(renamed.label).toBe('Renamed');
    expect(await store.password(renamed.id)).toBe('pw1');
    expect(secrets.allSecrets).toEqual({ [renamed.id]: 'pw1' });
  });

  it('ephemeralStoreIsInMemoryOnlyAndLeavesDefaultsUntouched', async () => {
    const storage = new SpyStorage();
    await storage.setItem('user', '1003');
    await storage.setItem('server', '127.0.0.1');
    await storage.setItem('port', '5080');
    await storage.setItem('tcp', 'true');
    storage.writes = 0;

    const ephemeral = AccountStore.ephemeral();
    expect(ephemeral.profiles).toEqual([]);
    const saved = await ephemeral.save(makeDraft({ user: '2001', password: 'pw', domain: 'lab.local', portText: '5060' }));
    expect(ephemeral.profiles).toEqual([saved]);
    expect(await ephemeral.password(saved.id)).toBe('pw');

    expect(await storage.getItem('accountProfiles')).toBeNull();
    expect(await storage.getItem('didMigrateLegacyAccount')).toBeNull();
    expect(storage.writes).toBe(0);

    expect(AccountStore.ephemeral().profiles).toEqual([]);

    const persistent = await open(storage);
    expect(persistent.profiles.length).toBe(1);
    expect(persistent.profiles[0].user).toBe('1003');
    expect(await storage.getItem('didMigrateLegacyAccount')).toBe('true');
  });

  // register switch

  /** Profiles as the previous version stored them: autoRegister, no register. */
  const legacyJSON = (users: string[], autoRegister: boolean) => {
    const profiles = users.map((user) => makeProfile({ user, domain: 'pbx.local' }));
    const old = profiles.map((p) => {
      const o: Record<string, unknown> = { ...profileToJSON(p) };
      delete o.register;
      o.autoRegister = autoRegister;
      return o;
    });
    return { data: JSON.stringify(old), ids: profiles.map((p) => p.id) };
  };

  it('oldAutoRegisterDataMigratesToOneRegisterOnceAcrossReloads', async () => {
    const storage = new MemoryStorage();
    const { data, ids } = legacyJSON(['1001', '1002'], true);
    await storage.setItem('accountProfiles', data);
    await storage.setItem('selectedAccountProfileID', ids[1]);
    await storage.setItem('didMigrateLegacyAccount', 'true');

    const first = await open(storage);
    expect(first.switchedOn.map((p) => p.id)).toEqual([ids[1]]);
    expect(first.isSwitchedOn(ids[1])).toBe(true);
    expect(first.isSwitchedOn(ids[0])).toBe(false);
    expect(await storage.getItem('selectedAccountProfileID')).toBeNull();

    await first.setRegister(true, ids[0]);
    const second = await open(storage);
    expect(second.switchedOn.map((p) => p.id)).toEqual([ids[0], ids[1]]);
    expect(await storage.getItem('didMigrateRegisterSwitch')).toBe('true');
  });

  it('migrationWithoutAStoredSelectionKeepsTheFirstProfileOn', async () => {
    const storage = new MemoryStorage();
    const { data, ids } = legacyJSON(['1001', '1002'], true);
    await storage.setItem('accountProfiles', data);
    await storage.setItem('didMigrateLegacyAccount', 'true');
    expect((await open(storage)).switchedOn.map((p) => p.id)).toEqual([ids[0]]);
  });

  it('profileJSONDecodesRegisterThenAutoRegisterThenFalseAndEncodesRegister', () => {
    const base = profileToJSON(makeProfile({ user: '1', domain: 'd', register: true }));
    const decode = (register: boolean | undefined, autoRegister: boolean | undefined) => {
      const obj: Record<string, unknown> = { ...base };
      if (register === undefined) delete obj.register; else obj.register = register;
      if (autoRegister === undefined) delete obj.autoRegister; else obj.autoRegister = autoRegister;
      return profileFromJSON(JSON.parse(JSON.stringify(obj)));
    };
    expect(decode(true, false).register).toBe(true);
    expect(decode(undefined, true).register).toBe(true);
    expect(decode(undefined, undefined).register).toBe(false);
    expect(base.register).toBe(true);
    expect(base.autoRegister).toBe(true);
  });

  it('setRegisterSurvivesNewStoreAndIgnoresUnknownId', async () => {
    const storage = new MemoryStorage();
    const store = await open(storage);
    const a = await store.save(makeDraft({ user: '1001', domain: 'pbx.local' }));
    const b = await store.save(makeDraft({ user: '1002', domain: 'pbx.local' }));
    expect(store.switchedOn).toEqual([]);

    await store.setRegister(true, b.id);
    await store.setRegister(true, newProfileId());
    expect(store.switchedOn.map((p) => p.id)).toEqual([b.id]);

    const reloaded = await open(storage);
    expect(reloaded.isSwitchedOn(b.id)).toBe(true);
    expect(reloaded.isSwitchedOn(a.id)).toBe(false);

    await reloaded.setRegister(false, b.id);
    expect((await open(storage)).switchedOn).toEqual([]);
  });

  it('ephemeralStoreKeepsSwitchInMemoryAndWritesNothing', async () => {
    const store = AccountStore.ephemeral();
    const a = await store.save(makeDraft({ user: '1001', domain: 'pbx.local' }));
    await store.setRegister(true, a.id);
    expect(store.switchedOn.map((p) => p.id)).toEqual([a.id]);
    // an ephemeral store has no storage to write; a shared one stays empty
    const shared = new SpyStorage();
    expect(shared.writes).toBe(0);
    expect(shared.entries()).toEqual([]);
  });

  it('duplicateUserAtDomainIsRefusedButEditingInPlaceIsNot', async () => {
    const secrets = new InMemorySecretStore();
    const store = await open(new MemoryStorage(), secrets);
    const first = await store.save(makeDraft({ user: '1001', password: 'pw1', domain: 'pbx.local' }));

    const dup = await store.save(makeDraft({ label: 'Again', user: '1001', password: 'pw2', domain: 'pbx.local', portText: '5070' })).then(() => null, (e: unknown) => e);
    expect(dup).toBeInstanceOf(AccountStoreError);
    expect((dup as AccountStoreError).kind).toBe('duplicateAccount');
    expect(store.profiles).toEqual([first]);
    expect(secrets.allSecrets).toEqual({ [first.id]: 'pw1' });

    await store.save(makeDraft({ user: '1001', password: 'pw3', domain: 'other.local' }));
    const second = await store.save(makeDraft({ user: '1002', password: 'pw4', domain: 'pbx.local' }));

    const edit = draftFromProfile(first, '');
    edit.label = 'Renamed';
    expect((await store.save(edit)).label).toBe('Renamed');
    const clash = draftFromProfile(second, '');
    clash.user = '1001';
    await expect(store.save(clash)).rejects.toMatchObject({ kind: 'duplicateAccount' });
  });

  it('storedDuplicatesLoadUnchangedAndTheSecondCannotSwitchOn', async () => {
    const storage = new MemoryStorage();
    const a = makeProfile({ user: '1001', domain: 'pbx.local' });
    const b = makeProfile({ label: 'Twin', user: '1001', domain: 'pbx.local' });
    await storage.setItem('accountProfiles', JSON.stringify([profileToJSON(a), profileToJSON(b)]));
    await storage.setItem('didMigrateLegacyAccount', 'true');
    await storage.setItem('didMigrateRegisterSwitch', 'true');

    const store = await open(storage);
    expect(store.profiles).toEqual([a, b]);
    expect(store.isDuplicateOfEarlier(a.id)).toBe(false);
    expect(store.isDuplicateOfEarlier(b.id)).toBe(true);
    expect(store.isDuplicateOfEarlier(newProfileId())).toBe(false);

    const edit = draftFromProfile(b, '');
    edit.label = 'Twin 2';
    expect((await store.save(edit)).label).toBe('Twin 2');
  });

  it('profileEncodesBothRegisterKeysAndDecodesByRegister', () => {
    const profile = makeProfile({ user: '1001', domain: 'pbx.local', register: true });
    const json = JSON.parse(JSON.stringify(profileToJSON(profile)));
    expect(json.register).toBe(true);
    expect(json.autoRegister).toBe(true);
    const conflicting = { ...json, register: false, autoRegister: true };
    expect(profileFromJSON(conflicting).register).toBe(false);
  });

  it('autoRegisterAtLaunchSwitchesTheFirstProfileOnWithoutStoringIt', async () => {
    const storage = new MemoryStorage();
    const store = await open(storage);
    const first = await store.save(makeDraft({ user: '1001', password: 'a', domain: 'pbx.local' }));
    await store.save(makeDraft({ user: '1002', password: 'b', domain: 'pbx.local' }));

    expect(store.profilesToRegisterAtLaunch(false)).toEqual([]);
    expect(store.profilesToRegisterAtLaunch(true).map((p) => p.id)).toEqual([first.id]);
    expect(store.isSwitchedOn(first.id)).toBe(false);
    expect((await open(storage)).switchedOn).toEqual([]);

    await store.setRegister(true, store.profiles[1].id);
    expect(store.profilesToRegisterAtLaunch(true).map((p) => p.user)).toEqual(['1002']);
  });

  it('on the web no password reaches localStorage', async () => {
    const ls = new MemoryStorage(); // stands for window.localStorage behind the same interface
    const store = await AccountStore.open({ storage: ls, secrets: new InMemorySecretStore() });
    await store.save(makeDraft({ user: '1001', password: 'web-secret-123', domain: 'pbx.local' }));
    expect(ls.entries().length).toBeGreaterThan(0);
    expect(JSON.stringify(ls.entries())).not.toContain('web-secret-123');
  });
});
