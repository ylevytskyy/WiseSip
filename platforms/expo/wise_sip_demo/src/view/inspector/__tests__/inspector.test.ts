import { formatBytes } from '../QualityCards';
import { chartPoints, chartWindow } from '../Sparkline';

describe('formatBytes (Foundation ByteCountFormatter, binary)', () => {
  it('writes 302080 bytes as 295 KB', () => expect(formatBytes(302080)).toBe('295 KB'));
  it('writes exact mebibytes without a decimal', () => expect(formatBytes(2 * 1024 * 1024)).toBe('2 MB'));
  it('keeps one decimal of a mebibyte', () => expect(formatBytes(1.5 * 1024 * 1024)).toBe('1.5 MB'));
  it('writes a few bytes as bytes', () => expect(formatBytes(512)).toBe('512 bytes'));
});

describe('chartWindow (SparkTile.window)', () => {
  it('spans five seconds when there is less', () => expect(chartWindow([[{ x: 3, y: 1 }, { x: 4.2, y: 1 }]])).toEqual([3, 8]));
  it('spans the data when it is longer than five seconds', () => expect(chartWindow([[{ x: 0, y: 1 }, { x: 29, y: 1 }]])).toEqual([0, 29]));
  it('is 0 to 5 without data', () => expect(chartWindow([[]])).toEqual([0, 5]));
});

describe('chartPoints', () => {
  const box = { width: 100, height: 30 };
  it('puts a constant positive series on the top edge', () => {
    const [line] = chartPoints([[{ x: 0, y: 50 }, { x: 5, y: 50 }]], box);
    expect(line).toEqual([{ x: 0, y: 0 }, { x: 100, y: 0 }]);
  });
  it('puts an all-zero series in the middle', () => {
    const [line] = chartPoints([[{ x: 0, y: 0 }, { x: 5, y: 0 }]], box);
    expect(line.map((p) => p.y)).toEqual([15, 15]);
  });
  it('scales between zero at the bottom and the largest value at the top', () => {
    const [line] = chartPoints([[{ x: 0, y: 0 }, { x: 5, y: 10 }, { x: 2.5, y: 5 }]], box);
    expect(line.map((p) => p.y)).toEqual([30, 0, 15]);
  });
});
