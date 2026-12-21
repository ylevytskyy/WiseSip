import { tileLayout } from '../tileLayout';

describe('tileLayout', () => {
  it('puts four tiles two by two, not three and one', () => {
    expect(tileLayout(4, { width: 590, height: 400 })).toEqual({ columns: 2, tile: { width: 260, height: 195 } });
  });
  it('stacks two tiles in one column in a tall area', () => {
    expect(tileLayout(2, { width: 300, height: 600 })).toEqual({ columns: 1, tile: { width: 300, height: 225 } });
  });
  it('falls back to one pixel for an area with no room', () => {
    expect(tileLayout(3, { width: 0, height: 0 })).toEqual({ columns: 1, tile: { width: 1, height: 1 } });
  });
});
