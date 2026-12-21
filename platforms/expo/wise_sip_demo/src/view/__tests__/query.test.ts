import { parseQuery } from '../query';

describe('parseQuery', () => {
  it('reads theme and language from the address', () => {
    expect(parseQuery('?theme=light&lang=pl')).toEqual({ theme: 'light', lang: 'pl', flat: false });
  });

  it('leaves theme and language open when the address does not give a known one, so the saved choice decides', () => {
    expect(parseQuery('')).toEqual({ theme: undefined, lang: undefined, flat: false });
    expect(parseQuery('?theme=x&lang=de')).toEqual({ theme: undefined, lang: undefined, flat: false });
    expect(parseQuery('?theme=dark').lang).toBeUndefined();
  });

  it('draws flat, as the in-app capture does, only for capture=flat', () => {
    expect(parseQuery('?capture=flat').flat).toBe(true);
    expect(parseQuery('?capture=glass').flat).toBe(false);
    expect(parseQuery('?accounts=1001').flat).toBe(false);
  });

  it('ignores the keys of the launch (accounts, script, clock, preview, incoming)', () => {
    expect(parseQuery('?accounts=1001:x&script=wait=3&clock=2026-01-01T07:05:13&preview=2&incoming=1003:6')).toEqual({ theme: undefined, lang: undefined, flat: false });
  });
});
