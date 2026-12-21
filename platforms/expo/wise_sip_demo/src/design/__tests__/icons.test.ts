import glyphs from '@expo/vector-icons/build/vendor/react-native-vector-icons/glyphmaps/MaterialCommunityIcons.json';
import { iconTable } from '../icons';

describe('icon table', () => {
  it('maps every SF Symbol to a MaterialCommunityIcons glyph that exists', () => {
    const names = Object.keys(iconTable);
    expect(names.length).toBeGreaterThan(30);
    for (const name of names) expect(glyphs).toHaveProperty(iconTable[name as keyof typeof iconTable]);
  });

  it('covers the symbols the Swift views use', () => {
    for (const name of ['phone.fill', 'video.fill', 'phone.down.fill', 'sidebar.left', 'sidebar.right', 'arrow.triangle.merge']) {
      expect(iconTable).toHaveProperty([name]);
    }
  });
});
