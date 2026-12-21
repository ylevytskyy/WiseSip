import { expect, test } from '@playwright/test';
import { inspector, LIMIT, MEAN_LIMIT, measure, referenceCrop, withinLimits } from './compare';

// The comparison itself must be able to fail: a wrong colour and a wiped block both have to be refused.
test.describe('the comparison harness', () => {
  const reference = () => referenceCrop('idle', inspector);

  test('an identical picture passes both gates', () => {
    const m = measure(reference(), reference(), inspector);
    expect(m.share).toBe(0);
    expect(m.mean).toBe(0);
    expect(withinLimits(m)).toBe(true);
  });

  test('a uniform +20 shift of every channel fails the colour gate', () => {
    const actual = reference();
    for (let i = 0; i < actual.data.length; i += 4) for (let c = 0; c < 3; c++) actual.data[i + c] = Math.min(255, actual.data[i + c] + 20);
    const m = measure(actual, reference(), inspector);
    expect(m.mean).toBeGreaterThan(MEAN_LIMIT);
    expect(withinLimits(m)).toBe(false);
  });

  test('a wiped 288x40 block fails the gates', () => {
    const actual = reference();
    for (let y = 100; y < 140; y++) {
      for (let x = 0; x < 288; x++) {
        const i = (y * actual.width + x) * 4;
        actual.data[i] = actual.data[i + 1] = actual.data[i + 2] = 0;
        actual.data[i + 3] = 255;
      }
    }
    const m = measure(actual, reference(), inspector);
    expect(m.share).toBeGreaterThan(LIMIT);
    expect(withinLimits(m)).toBe(false);
  });
});
