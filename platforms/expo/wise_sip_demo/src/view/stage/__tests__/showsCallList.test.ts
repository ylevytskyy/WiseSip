import { showsCallList } from '../Stage';

describe('showsCallList', () => {
  it('hides the one-call card on a phone: the pill and the hero already carry it', () => {
    expect(showsCallList(true, 1)).toBe(false);
  });

  it('keeps the list on a phone with two or more calls', () => {
    expect(showsCallList(true, 2)).toBe(true);
    expect(showsCallList(true, 3)).toBe(true);
  });

  it('is unchanged on the wide layout', () => {
    expect(showsCallList(false, 1)).toBe(true);
    expect(showsCallList(false, 2)).toBe(true);
  });

  it('draws nothing with no calls', () => {
    expect(showsCallList(true, 0)).toBe(false);
    expect(showsCallList(false, 0)).toBe(false);
  });
});
