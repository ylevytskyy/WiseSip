import en from '../en';
import pl from '../pl';
import uk from '../uk';

const tables: Record<string, Record<string, string>> = { en, uk, pl };

describe('localization tables', () => {
  const enKeys = Object.keys(en).sort();

  it('en holds the full localization set', () => {
    expect(enKeys.length).toBeGreaterThan(200);
    expect(en.registrationOnline).toBe('Online');
    expect(en.accountEditorDeleteConfirmMessage).toBe('Remove "%@" and its saved password from Keychain?');
  });

  it.each(['en', 'uk', 'pl'])('%s has exact key parity with en', (lang) => {
    const table = tables[lang];
    expect(Object.keys(table).sort()).toEqual(enKeys);
    for (const key of enKeys) {
      expect(typeof table[key]).toBe('string');
      expect(table[key].length).toBeGreaterThan(0);
    }
  });
});
