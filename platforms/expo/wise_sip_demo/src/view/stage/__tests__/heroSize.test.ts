import { heroSize } from '../AudioCallView';

describe('heroSize', () => {
  it('draws the full avatar from 380 pt, a compact one from 200, only text below', () => {
    expect(heroSize(500)).toBe('full');
    expect(heroSize(380)).toBe('full');
    expect(heroSize(379)).toBe('compact');
    expect(heroSize(200)).toBe('compact');
    expect(heroSize(199)).toBe('text');
    expect(heroSize(0)).toBe('text');
  });
});
