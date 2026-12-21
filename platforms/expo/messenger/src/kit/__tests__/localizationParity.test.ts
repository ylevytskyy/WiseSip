// Port of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/LocalizationParityTests.swift (case names kept),
// plus one case of this app: the generated src/l10n tables equal the Swift sources (run scripts/strings-to-ts.mjs).
// It reads the Swift .strings files itself, with its own parser, so a generator bug cannot hide here.
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

import en from '../../l10n/en';
import uk from '../../l10n/uk';

type Table = Record<string, string>;

/** Every string table of the app (one per feature) has the same keys in English and in Ukrainian. */
const StringsParity = {
  languages: ['en', 'uk'] as const,

  /** The Swift Messenger's resources, found from this file: src/kit/__tests__ up to platforms/. */
  resources: join(__dirname, '..', '..', '..', '..', '..', 'swift', 'Examples', 'Messenger', 'Sources', 'WiseSipMessenger', 'Resources'),

  /** The names of the tables (file names without ".strings") under any language folder of `resources`. */
  tables(resources: string): string[] {
    const names = new Set<string>();
    for (const folder of readdirSync(resources).filter((f) => f.endsWith('.lproj'))) {
      for (const file of readdirSync(join(resources, folder)).filter((f) => f.endsWith('.strings'))) {
        names.add(file.slice(0, -'.strings'.length));
      }
    }
    return [...names].sort();
  },

  /** The table's strings, or undefined when the language has no such file; throws on text that is not a strings file. */
  load(table: string, language: string, resources: string): Table | undefined {
    const path = join(resources, `${language}.lproj`, `${table}.strings`);
    if (!existsSync(path)) return undefined;
    return parseStrings(readFileSync(path, 'utf8'), path);
  },

  /**
   * The problems of one table, each naming the table and the key: a key in one language only, a table in one
   * language only, an empty value.
   */
  problems(table: string, tables: Partial<Record<string, Table>>): string[] {
    const found: string[] = [];
    for (const language of StringsParity.languages) {
      if (tables[language] === undefined) found.push(`${table}.strings: no table in ${language}.lproj`);
    }
    const present = StringsParity.languages.flatMap((language) => {
      const strings = tables[language];
      return strings ? [[language, strings] as const] : [];
    });
    const allKeys = [...new Set(present.flatMap(([, strings]) => Object.keys(strings)))].sort();
    for (const key of allKeys) {
      for (const [language, strings] of present) {
        if (!(key in strings)) found.push(`${table}.strings: key '${key}' is missing from ${language}.lproj`);
      }
      for (const [language, strings] of present) {
        if (key in strings && strings[key].trim() === '') found.push(`${table}.strings: key '${key}' is empty in ${language}.lproj`);
      }
    }
    return found;
  },
};

const quoted = String.raw`"((?:[^"\\]|\\.)*)"`;

function unescape(s: string): string {
  return s.replace(/\\(U[0-9a-fA-F]{4}|u[0-9a-fA-F]{4}|.)/g, (_, c: string) => {
    if (c.length === 5) return String.fromCharCode(parseInt(c.slice(1), 16));
    return ({ n: '\n', t: '\t', r: '\r' } as Table)[c] ?? c;
  });
}

/** An old-style plist of strings: comments, then "key" = "value"; pairs. Anything else is an error. */
function parseStrings(text: string, path: string): Table {
  const table: Table = {};
  const pair = new RegExp(String.raw`^\s*${quoted}\s*=\s*${quoted}\s*;`);
  let rest = text.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
  while (rest.trim() !== '') {
    const m = pair.exec(rest);
    if (!m) throw new Error(`${path}: not a strings file near ${JSON.stringify(rest.trim().slice(0, 40))}`);
    table[unescape(m[1])] = unescape(m[2]);
    rest = rest.slice(m[0].length);
  }
  return table;
}

describe('LocalizationParity', () => {
  it('aKeyInOneLanguageOnlyIsNamedWithItsTable', () => {
    const found = StringsParity.problems('Chats', {
      en: { 'chat.title': 'Chats', 'chat.new': 'New chat' },
      uk: { 'chat.title': 'Чати', 'chat.extra': 'Зайве' },
    });
    expect(found).toContain("Chats.strings: key 'chat.new' is missing from uk.lproj");
    expect(found).toContain("Chats.strings: key 'chat.extra' is missing from en.lproj");
    expect(found).toHaveLength(2);
  });

  it('aTableInOneLanguageOnlyIsNamed', () => {
    const found = StringsParity.problems('Calls', { en: { 'call.title': 'Calls' } });
    expect(found).toEqual(['Calls.strings: no table in uk.lproj']);
  });

  it('everyTableUnderResourcesHasTheSameKeysInBothLanguages', () => {
    const resources = StringsParity.resources;
    const tables = StringsParity.tables(resources);
    expect(tables).toContain('Common');
    const all: string[] = [];
    for (const table of tables) {
      const byLanguage: Partial<Record<string, Table>> = {};
      for (const language of StringsParity.languages) byLanguage[language] = StringsParity.load(table, language, resources);
      all.push(...StringsParity.problems(table, byLanguage));
    }
    expect(all).toEqual([]);
  });

  it('theGeneratedTablesEqualTheSwiftSources', () => {
    const resources = StringsParity.resources;
    const generated: Record<string, Table> = { en, uk };
    for (const language of StringsParity.languages) {
      const merged: Table = {};
      for (const table of StringsParity.tables(resources)) Object.assign(merged, StringsParity.load(table, language, resources));
      // A failure here means src/l10n is stale: run `node scripts/strings-to-ts.mjs`.
      expect({ language, strings: generated[language] }).toEqual({ language, strings: merged });
    }
  });
});
