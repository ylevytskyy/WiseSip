// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/AccountFormTests.swift (case names kept), plus the
// localised editor errors (new). expo-file-system is mocked for the CA importer: a map of file URIs to their contents.
import { AccountForm, AppearanceStore, colorScheme, formErrorText, type KeyValueStorage } from '../accountForm';
import { CADirectory, importCA } from '../caImport';
import { MemoryChatStore } from '../memoryStore';
import type { AccountProfile } from '../models';
import { setLanguage } from '../../l10n/strings';

jest.mock('expo-file-system', () => {
  const files = new Map<string, string>();
  const dirs = new Set<string>();
  const join = (parts: unknown[]): string =>
    parts.map((p) => (typeof p === 'string' ? p : (p as { uri: string }).uri)).join('/').replace(/([^:/])\/+/g, '$1/');
  class File {
    readonly uri: string;
    constructor(...parts: unknown[]) {
      this.uri = join(parts);
    }
    get name(): string {
      return decodeURIComponent(this.uri.slice(this.uri.lastIndexOf('/') + 1));
    }
    get exists(): boolean {
      return files.has(this.uri);
    }
    async copy(destination: File): Promise<void> {
      const content = files.get(this.uri);
      if (content === undefined) throw new Error(`no file ${this.uri}`);
      if (files.has(destination.uri)) throw new Error(`exists ${destination.uri}`);
      files.set(destination.uri, content);
    }
    delete(): void {
      if (!files.delete(this.uri)) throw new Error(`no file ${this.uri}`);
    }
  }
  class Directory {
    readonly uri: string;
    constructor(...parts: unknown[]) {
      this.uri = join(parts);
    }
    get exists(): boolean {
      return dirs.has(this.uri);
    }
    create(): void {
      dirs.add(this.uri);
    }
  }
  return { File, Directory, files, dirs };
});

// eslint-disable-next-line @typescript-eslint/no-require-imports
const fs = require('expo-file-system') as { files: Map<string, string>; dirs: Set<string> };

function memoryStorage(): KeyValueStorage & { items: Map<string, string> } {
  const items = new Map<string, string>();
  return {
    items,
    getItem: async (key) => items.get(key) ?? null,
    setItem: async (key, value) => {
      items.set(key, value);
    },
  };
}

afterEach(() => setLanguage('en'));

describe('AccountForm', () => {
  // 1
  it('aNewFormIsTLSOn5061', () => {
    const form = new AccountForm();
    expect(form.transport).toBe('tls');
    expect(form.portText).toBe('5061');
    expect(form.showsUDPWarning).toBe(false);
    expect(form.registers).toBe(true);
  });

  // 1
  it('switchingToUDPSetsPort5060AndShowsTheWarning', () => {
    const form = new AccountForm();
    form.setTransport('udp');
    expect(form.portText).toBe('5060');
    expect(form.showsUDPWarning).toBe(true);
    form.setTransport('tls');
    expect(form.portText).toBe('5061');
    expect(form.showsUDPWarning).toBe(false);
  });

  // 1
  it('aCustomPortSurvivesASwitchOnlyWhenItWasNotTheDefault', () => {
    const form = new AccountForm();
    form.portText = '6000';
    form.setTransport('tcp');
    expect(form.portText).toBe('6000');
  });

  // 1
  it('anEmptyUserAnEmptyDomainOrAPortOfZeroIsRefusedWithAReason', () => {
    const form = new AccountForm('1211', '127.0.0.1', 'pw');
    expect(form.validate()).toBeNull();
    form.user = '  ';
    expect(form.validate()).toBe('emptyUser');
    form.user = '1211';
    form.domain = '';
    expect(form.validate()).toBe('emptyDomain');
    form.domain = '127.0.0.1';
    form.portText = '0';
    expect(form.validate()).toBe('badPort');
    form.portText = 'abc';
    expect(form.validate()).toBe('badPort');
    form.portText = '70000';
    expect(form.validate()).toBe('badPort');
    form.portText = '5061';
    form.password = '';
    expect(form.validate()).toBe('emptyPassword');
  });

  // 1
  it('editingASavedProfileFillsTheFormAndKeepsItsPort', () => {
    const profile: AccountProfile = {
      user: '1212',
      domain: 'pbx.example',
      port: 7000,
      transportRaw: 'tcp',
      caFileName: 'ca.pem',
      registers: false,
      profileName: 'Anna',
    };
    const form = AccountForm.fromProfile(profile, 'secret');
    expect(form.user).toBe('1212');
    expect(form.domain).toBe('pbx.example');
    expect(form.portText).toBe('7000');
    expect(form.transport).toBe('tcp');
    expect(form.caFileName).toBe('ca.pem');
    expect(form.registers).toBe(false);
    expect(form.profileName).toBe('Anna');
    expect(form.password).toBe('secret');
    let other: AccountProfile = {
      user: 'x', domain: 'y', port: 1, transportRaw: 'tls', caFileName: null, registers: true, profileName: '',
    };
    form.apply(other);
    expect(other.port).toBe(7000);
    expect(other.transportRaw).toBe('tcp');
    expect(other.profileName).toBe('Anna');
    other = form.makeProfile();
    expect(other.user === '1212' && other.port === 7000).toBe(true);
  });

  // 2
  it('appearanceMapsToTheColorSchemeOverride', () => {
    expect(colorScheme('system')).toBeNull();
    expect(colorScheme('light')).toBe('light');
    expect(colorScheme('dark')).toBe('dark');
  });

  // 2
  it('appearanceSurvivesARestart', async () => {
    const storage = memoryStorage();
    expect(await new AppearanceStore(storage).appearance()).toBe('system');
    await new AppearanceStore(storage).setAppearance('dark');
    expect(await new AppearanceStore(storage).appearance()).toBe('dark');
    storage.items.set(AppearanceStore.key, 'garbage');
    expect(await new AppearanceStore(storage).appearance()).toBe('system');
  });

  it('aUserOfAnotherStoredAccountIsADuplicateOnAnyDomain', () => {
    const form = new AccountForm(' 1211 ', 'pbx.example', 'pw');
    expect(form.validate(['1212'])).toBeNull();
    expect(form.validate(['1211'])).toBe('duplicateUser');
    expect(form.validate()).toBeNull();
  });

  // 2
  it('theProfileNameIsStoredInTheProfileAndSurvivesASave', () => {
    const store = new MemoryChatStore();
    const form = new AccountForm('1211', '127.0.0.1', 'pw');
    form.profileName = 'Yuriy';
    store.saveProfile(form.makeProfile());
    expect(store.profiles()[0]?.profileName).toBe('Yuriy');
  });

  // 1
  it('theCAImporterCopiesTheFileIntoTheDataDirectoryUnderAResolvableName', async () => {
    const data = 'file:///data/ca';
    fs.files.set('file:///picked/my%20ca.pem', 'PEM');
    const name = await importCA({ uri: 'file:///picked/my%20ca.pem' }, data);
    expect(name).toBe('my ca.pem');
    expect(fs.files.get(`${data}/my ca.pem`)).toBe('PEM');
    // a second file of the same name does not overwrite the first
    fs.files.set('content://com.android.providers.downloads/document/42', 'OTHER');
    const second = await importCA({ uri: 'content://com.android.providers.downloads/document/42', name: 'my ca.pem' }, data);
    expect(second).not.toBe(name);
    expect(fs.files.get(`${data}/${name}`)).toBe('PEM');
    expect(fs.files.get(`${data}/${second}`)).toBe('OTHER');
  });

  // new: the Finder-style numbering, the directory made when missing, and a name without an extension
  it('theCAImporterNumbersClashesLikeFinderAndMakesTheDirectory', async () => {
    const data = 'file:///data/numbered';
    fs.files.set('file:///a/ca.pem', 'A');
    fs.files.set('file:///a/ca', 'B');
    expect(await importCA({ uri: 'file:///a/ca.pem' }, data)).toBe('ca.pem');
    expect(fs.dirs.has(data)).toBe(true);
    expect(await importCA({ uri: 'file:///a/ca.pem' }, data)).toBe('ca 2.pem');
    expect(await importCA({ uri: 'file:///a/ca.pem' }, data)).toBe('ca 3.pem');
    expect(await importCA({ uri: 'file:///a/ca' }, data)).toBe('ca');
    expect(await importCA({ uri: 'file:///a/ca' }, data)).toBe('ca 2');
  });

  // new: a picked name is a file name, never a path out of the data directory
  it('aPickedNameWithASlashKeepsOnlyItsLastPart', async () => {
    fs.files.set('content://provider/doc/7', 'C');
    expect(await importCA({ uri: 'content://provider/doc/7', name: '../../evil.pem' }, 'file:///data/safe')).toBe('evil.pem');
    expect(fs.files.get('file:///data/safe/evil.pem')).toBe('C');
  });

  // new: what AccountService reads and deletes by name
  it('theCADirectoryGivesTheNativePathOfAStoredFileAndDeletesIt', async () => {
    const directory = new CADirectory('file:///var/mobile/Data/ca%20files');
    expect(directory.path('my ca.pem')).toBe('/var/mobile/Data/ca files/my ca.pem');
    fs.files.set('file:///var/mobile/Data/ca%20files/my ca.pem', 'PEM');
    await directory.remove('my ca.pem');
    expect(fs.files.has('file:///var/mobile/Data/ca%20files/my ca.pem')).toBe(false);
    await expect(directory.remove('gone.pem')).resolves.toBeUndefined();
    fs.files.set('file:///picked/x.pem', 'X');
    expect(await directory.import({ uri: 'file:///picked/x.pem' })).toBe('x.pem');
    expect(fs.files.get('file:///var/mobile/Data/ca%20files/x.pem')).toBe('X');
  });

  // new: the editor's errors come from the l10n tables
  it('eachFormErrorHasItsLocalisedText', () => {
    expect(formErrorText('emptyUser')).toBe('Enter a user.');
    expect(formErrorText('emptyDomain')).toBe('Enter a domain.');
    expect(formErrorText('emptyPassword')).toBe('Enter a password.');
    expect(formErrorText('badPort')).toBe('The port must be from 1 to 65535.');
    expect(formErrorText('duplicateUser')).toBe('An account with this user already exists.');
    setLanguage('uk');
    expect(formErrorText('duplicateUser')).toBe('Обліковий запис із таким користувачем уже існує.');
  });
});
