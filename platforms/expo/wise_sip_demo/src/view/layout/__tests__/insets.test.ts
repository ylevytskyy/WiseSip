import { parseInsets, panelTop } from '../insets';

describe('parseInsets', () => {
  it('reads top, right, bottom, left from insets= in the address', () => {
    expect(parseInsets('?accounts=1001&insets=47,0,34,0')).toEqual({ top: 47, right: 0, bottom: 34, left: 0 });
  });

  it('gives nothing when the key is absent or not four numbers', () => {
    expect(parseInsets('')).toBeUndefined();
    expect(parseInsets('?insets=47,0,34')).toBeUndefined();
    expect(parseInsets('?insets=a,b,c,d')).toBeUndefined();
    expect(parseInsets('?insets=-1,0,0,0')).toBeUndefined();
  });
});

describe('panelTop', () => {
  it('starts a panel below the two top buttons: 14 pt margin, 28 pt buttons, 8 pt gap, under the status bar', () => {
    expect(panelTop({ top: 0, right: 0, bottom: 0, left: 0 })).toBe(50);
    expect(panelTop({ top: 47, right: 0, bottom: 34, left: 0 })).toBe(97);
  });
});
