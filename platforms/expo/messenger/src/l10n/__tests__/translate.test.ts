import { format, getLanguage, setLanguage, t } from '../strings';

describe('t', () => {
  afterEach(() => setLanguage('en'));

  it('speaks English by default', () => {
    expect(getLanguage()).toBe('en');
    expect(t('tab.chats')).toBe('Chats');
  });

  it('fills %lld from the argument', () => {
    expect(t('conv.bytesleft', 12)).toBe('12 bytes left');
    expect(t('chat.undecryptable.many', 3)).toBe('Could not decrypt 3 messages');
  });

  it('fills %@ and %d from the arguments in order', () => {
    // No Messenger string has %@ or %d yet, so the formatter is checked on its own.
    expect(format('%@ called %d times, %lld missed', 'Alex', 3, 1)).toBe('Alex called 3 times, 1 missed');
    expect(format('100% sure, %@', 'yes')).toBe('100% sure, yes');
  });

  it('speaks the chosen language', () => {
    setLanguage('uk');
    expect(t('tab.settings')).toBe('Налаштування');
    expect(t('calls.missed')).toBe('Пропущений');
  });

  it('leaves a placeholder without an argument as it is', () => {
    expect(t('conv.bytesleft')).toBe('%lld bytes left');
  });
});
