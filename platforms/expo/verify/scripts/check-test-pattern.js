#!/usr/bin/env node
// Checks that a screenshot shows the synthetic camera's test pattern: a large share of saturated, colourful pixels in the stage
// (the middle of the screen). A call screenshot has it; the idle screen (white, grey and a few small coloured controls) does not.
// Usage: node check-test-pattern.js <screenshot.png>   prints "share=<0..1>"; exit 0 when it shows the pattern, 1 when it does not, 2 on a bad file.
const fs = require('node:fs');
const { PNG } = require('pngjs');

/** The stage: the middle of the screen, from 20% to 80% of its height (the bars and the control bar are outside it). */
const STAGE_FROM = 0.2;
const STAGE_TO = 0.8;
/** A pixel is colourful when its saturation is at least this and it is not nearly black. */
const MIN_SATURATION = 0.5;
const MIN_VALUE = 0.3;
/** The share of colourful pixels in the stage that a picture must reach. */
const MIN_SHARE = 0.25;

/** The share (0..1) of colourful pixels in the stage of a PNG given as a Buffer. Throws when it is not a PNG. */
function patternShare(buffer) {
  const png = PNG.sync.read(buffer);
  const from = Math.floor(png.height * STAGE_FROM);
  const to = Math.floor(png.height * STAGE_TO);
  let colourful = 0;
  let total = 0;
  for (let y = from; y < to; y++) {
    for (let x = 0; x < png.width; x++) {
      const i = (y * png.width + x) * 4;
      const max = Math.max(png.data[i], png.data[i + 1], png.data[i + 2]);
      const min = Math.min(png.data[i], png.data[i + 1], png.data[i + 2]);
      total += 1;
      if (max / 255 >= MIN_VALUE && (max - min) / max >= MIN_SATURATION) colourful += 1;
    }
  }
  return total === 0 ? 0 : colourful / total;
}

const hasTestPattern = (buffer) => patternShare(buffer) >= MIN_SHARE;

module.exports = { patternShare, hasTestPattern, MIN_SHARE };

if (require.main === module) {
  try {
    const share = patternShare(fs.readFileSync(process.argv[2] ?? ''));
    console.log('share=' + share.toFixed(3));
    process.exit(share >= MIN_SHARE ? 0 : 1);
  } catch (error) {
    console.error('check-test-pattern: ' + (error instanceof Error ? error.message : String(error)));
    process.exit(2);
  }
}
