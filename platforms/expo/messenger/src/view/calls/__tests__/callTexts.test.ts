// The call screens' words (src/view/calls/callTexts.ts): the Swift WiseSipUI package's own table, which the Swift
// Messenger's call screens show, copied key for key; and how an end and the clock are said (Swift `CallView`).
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { setLanguage } from '../../../l10n/strings';
import { callClock, callText, endText, WISESIP_UI } from '../callTexts';

const resources = join(__dirname, '../../../../../../swift/Sources/WiseSipUI/Resources');

function swiftTable(language: string): Record<string, string> {
  const table: Record<string, string> = {};
  for (const line of readFileSync(join(resources, `${language}.lproj/Localizable.strings`), 'utf8').split('\n')) {
    const m = /^"([^"]+)"\s*=\s*"((?:[^"\\]|\\.)*)";/.exec(line);
    if (m) table[m[1]] = m[2];
  }
  return table;
}

afterEach(() => setLanguage('en'));

describe('call texts', () => {
  it.each(['en', 'uk'] as const)('the %s table equals the WiseSipUI one', (language) => {
    expect(WISESIP_UI[language]).toEqual(swiftTable(language));
  });

  it('a text is said in the app language', () => {
    expect(callText('incoming.answer')).toBe('Answer');
    setLanguage('uk');
    expect(callText('incoming.answer')).toBe('Відповісти');
  });

  it('the kind of an end decides its text', () => {
    expect(endText({ kind: 'remoteHangup', sipStatus: null, reason: '', report: '' })).toBe('The other side ended the call');
    expect(endText({ kind: 'localDeclined', sipStatus: null, reason: '', report: '' })).toBe('Declined');
  });

  it('a rejection with a status names it, without one it does not', () => {
    expect(endText({ kind: 'rejected', sipStatus: 403, reason: 'Forbidden', report: '' })).toBe('Rejected (403)');
    expect(endText({ kind: 'rejected', sipStatus: null, reason: '', report: '' })).toBe('Rejected');
  });

  it('an unknown end shows the Core reason, else the generic text', () => {
    expect(endText({ kind: 'unknown', sipStatus: null, reason: 'odd', report: '' })).toBe('odd');
    expect(endText({ kind: 'unknown', sipStatus: null, reason: '', report: '' })).toBe('Call ended');
  });

  it('the clock is minutes and seconds, two digits each', () => {
    expect(callClock(4)).toBe('00:04');
    expect(callClock(754.9)).toBe('12:34');
    expect(callClock(-3)).toBe('00:00');
  });
});
