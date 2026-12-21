// The store lives in the run's data directory, as Swift's `<dataDirectory>/Messenger.store`: a run with its own
// data-dir starts with its own chats and profiles, and a restart with the same data-dir finds them again.
import { databaseDirectory, openChatStore } from '../store.native';
const mockOpenDatabaseSync = jest.fn((..._args: unknown[]) => ({ execSync: jest.fn(), runSync: jest.fn(), getAllSync: jest.fn(() => []), getFirstSync: jest.fn(() => null) }));
jest.mock('expo-sqlite', () => ({ openDatabaseSync: (...args: unknown[]) => mockOpenDatabaseSync(...args) }));

describe('openChatStore', () => {
  beforeEach(() => mockOpenDatabaseSync.mockClear());

  it('opens messenger.db in the data directory it is given', () => {
    openChatStore('file:///var/mobile/Data/Documents/run-1/');
    expect(mockOpenDatabaseSync).toHaveBeenCalledWith('messenger.db', undefined, '/var/mobile/Data/Documents/run-1');
  });

  it('turns a file URI into the plain path expo-sqlite takes, escapes undone', () => {
    expect(databaseDirectory('file:///Users/me/My%20Run')).toBe('/Users/me/My Run');
    expect(databaseDirectory('/data/user/0/app/files/run')).toBe('/data/user/0/app/files/run');
  });
});
