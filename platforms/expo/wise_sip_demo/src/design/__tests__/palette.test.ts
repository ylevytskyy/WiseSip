import { dark, light } from '../palette';
import { radius, spacing } from '../tokens';

describe('tokens', () => {
  it('has the spacing and radius steps of the Swift DesignTokens', () => {
    expect(spacing).toEqual({ xxs: 4, xs: 6, sm: 8, md: 12, lg: 16, xl: 24 });
    expect(radius).toEqual({ sm: 8, md: 12, lg: 14 });
  });
});

describe('palette', () => {
  it('turns the dark Swift values into 8-bit rgba', () => {
    expect(dark.stage).toBe('rgba(9,10,17,1)');
    expect(dark.panel).toBe('rgba(18,19,27,1)');
    expect(dark.hairline).toBe('rgba(255,255,255,0.09)');
    expect(dark.input).toBe('rgba(0,0,0,0.28)');
    expect(dark.violet).toBe('rgba(130,110,255,1)');
  });

  it('turns the light Swift values into 8-bit rgba', () => {
    expect(light.stage).toBe('rgba(241,243,248,1)');
    expect(light.red).toBe('rgba(214,43,41,1)');
    expect(light.card).toBe('rgba(255,255,255,0.88)');
  });

  it('gives the stage text of each scheme as the Swift extension does', () => {
    expect(dark.stageText).toBe('rgba(255,255,255,0.95)');
    expect(light.stageSecondaryText).toBe('rgba(0,0,0,0.58)');
  });
});
