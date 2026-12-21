/**
 * @jest-environment node
 */
// The bundle must hold one React Native and one expo-modules-core: those of this app. wisesip-expo, a sibling directory,
// may have its own node_modules (its tests install them); Metro's hierarchical lookup would take its copies for the
// module's files, and a second React Native cannot see the native views the first registered (the call screen's
// WiseSipPreviewView failed with "View config getter callback … must be a function").
import path from 'path';

// eslint-disable-next-line @typescript-eslint/no-require-imports -- Metro's config is CommonJS
const config = require('../../metro.config.js') as { resolver: { blockList?: RegExp | RegExp[] } };

const app = path.resolve(__dirname, '../..');
const moduleRoot = path.resolve(app, '../wisesip-expo');

function blocked(file: string): boolean {
  const list = config.resolver.blockList;
  const patterns = list === undefined ? [] : Array.isArray(list) ? list : [list];
  return patterns.some((p) => p.test(file));
}

describe('metro config', () => {
  it("never reads wisesip-expo's own node_modules", () => {
    expect(blocked(path.join(moduleRoot, 'node_modules/react-native/index.js'))).toBe(true);
    expect(blocked(path.join(moduleRoot, 'node_modules/expo-modules-core/src/index.ts'))).toBe(true);
  });

  it("reads the module's sources and this app's node_modules", () => {
    expect(blocked(path.join(moduleRoot, 'src/views.tsx'))).toBe(false);
    expect(blocked(path.join(app, 'node_modules/react-native/index.js'))).toBe(false);
    expect(blocked(path.join(app, 'node_modules/expo-modules-core/src/index.ts'))).toBe(false);
  });
});

describe("Expo's own blocks", () => {
  it('stay in place', () => {
    expect(blocked(path.join(app, 'src/view/__tests__/routeStore.test.ts'))).toBe(true);
  });
});
