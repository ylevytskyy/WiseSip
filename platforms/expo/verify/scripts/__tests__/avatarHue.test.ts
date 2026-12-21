import { describe, expect, it } from 'bun:test';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { PNG } from 'pngjs';
import { Peer } from '../../../wise_sip_demo/src/kit/peer';

// Expected hues are read off the avatars in the reference pictures (HSV hue of a pixel near the top of each).
const reference = join(import.meta.dir, '..', '..', '..', '..', '..', 'specs', 'expo-sample', 'reference');
const ref = (name: string) => PNG.sync.read(readFileSync(join(reference, name + '.png')));
const hueAt = (png: PNG, x: number, y: number) => {
  const i = (y * png.width + x) * 4;
  const [r, g, b] = [png.data[i] / 255, png.data[i + 1] / 255, png.data[i + 2] / 255];
  const max = Math.max(r, g, b);
  const d = max - Math.min(r, g, b);
  const h = max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return (h / 6 + 1) % 1;
};
const apart = (a: number, b: number) => Math.min(Math.abs(a - b), 1 - Math.abs(a - b));

describe('Peer avatar hue', () => {
  it.each([
    ['sip:1003@172.20.0.2', 'audio-call', 582, 255],
    ['1001', 'idle', 42, 122],
    ['1003', 'accounts-main', 42, 160],
  ] as const)('gives %s the avatar colour of the reference picture', (raw, picture, x, y) => {
    expect(apart(new Peer(raw).hue, hueAt(ref(picture), x, y))).toBeLessThan(0.03);
  });
});
