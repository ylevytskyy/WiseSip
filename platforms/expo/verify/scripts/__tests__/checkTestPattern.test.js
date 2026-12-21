const { PNG } = require('pngjs');
const { patternShare, hasTestPattern, MIN_SHARE } = require('../check-test-pattern');

/** A w x h picture whose pixels are given by paint(x, y) -> [r, g, b]. */
function picture(w, h, paint) {
  const png = new PNG({ width: w, height: h });
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const [r, g, b] = paint(x, y);
      const i = (y * w + x) * 4;
      png.data[i] = r; png.data[i + 1] = g; png.data[i + 2] = b; png.data[i + 3] = 255;
    }
  }
  return PNG.sync.write(png);
}

describe('the test pattern in a screenshot', () => {
  it('is found in a screen filled with saturated colour gradients', () => {
    const colourful = picture(100, 200, (x) => (x < 50 ? [255, 0, 40] : [0, 80, 255]));
    expect(hasTestPattern(colourful)).toBe(true);
    expect(patternShare(colourful)).toBeGreaterThan(MIN_SHARE);
  });

  it('is not found in a white screen, a dark screen or a grey one', () => {
    for (const grey of [255, 0, 128]) {
      expect(hasTestPattern(picture(100, 200, () => [grey, grey, grey]))).toBe(false);
    }
  });

  it('is not found when colour covers only a small part of the stage (an avatar, a button)', () => {
    const shot = picture(100, 200, (x, y) => (x < 10 && y > 90 && y < 110 ? [0, 200, 80] : [240, 240, 240]));
    expect(hasTestPattern(shot)).toBe(false);
  });

  it('looks at the stage area only: colour in the top or bottom fifth does not count', () => {
    const shot = picture(100, 200, (x, y) => (y < 40 || y >= 160 ? [255, 0, 0] : [250, 250, 250]));
    expect(hasTestPattern(shot)).toBe(false);
  });

  it('rejects a file that is not a PNG', () => {
    expect(() => patternShare(Buffer.from('not a picture'))).toThrow();
  });
});
