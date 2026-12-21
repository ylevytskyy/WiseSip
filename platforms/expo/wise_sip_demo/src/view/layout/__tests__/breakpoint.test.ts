import { isWide, panelAfterResize, panelWidth, togglePanel, WIDE_MIN } from '../breakpoint';

describe('the narrow-layout breakpoint', () => {
  it('is three panes from 1000 pt wide', () => {
    expect(WIDE_MIN).toBe(1000);
    expect(isWide(1000)).toBe(true);
    expect(isWide(1180)).toBe(true);
  });

  it('is stage-only below 1000 pt', () => {
    expect(isWide(999.5)).toBe(false);
    expect(isWide(768)).toBe(false);
    expect(isWide(390)).toBe(false);
  });
});

describe('the panel over the stage', () => {
  it('opens a panel when none is open', () => {
    expect(togglePanel(null, 'sidebar')).toBe('sidebar');
    expect(togglePanel(null, 'inspector')).toBe('inspector');
  });

  it('closes the panel whose button is pressed again', () => {
    expect(togglePanel('sidebar', 'sidebar')).toBeNull();
    expect(togglePanel('inspector', 'inspector')).toBeNull();
  });

  it('swaps to the other panel so only one is open at a time', () => {
    expect(togglePanel('sidebar', 'inspector')).toBe('inspector');
    expect(togglePanel('inspector', 'sidebar')).toBe('sidebar');
  });

  it('closes the panel when the window grows past 1000', () => {
    expect(panelAfterResize('sidebar', 768, 1024)).toBeNull();
  });

  it('closes the panel when the window shrinks below 1000', () => {
    expect(panelAfterResize('inspector', 1024, 768)).toBeNull();
  });

  it('keeps the panel while the width stays on one side', () => {
    expect(panelAfterResize('sidebar', 768, 390)).toBe('sidebar');
    expect(panelAfterResize('inspector', 1000, 1180)).toBe('inspector');
  });
});

describe('panelWidth', () => {
  it('fills a phone window', () => {
    expect(panelWidth(375, 272)).toBe(375);
    expect(panelWidth(440, 272)).toBe(440);
  });

  it('keeps the fixed width past 440 pt, capped by the window', () => {
    expect(panelWidth(441, 272)).toBe(272);
    expect(panelWidth(466, 272)).toBe(272);
    expect(panelWidth(812, 272)).toBe(272);
    expect(panelWidth(250, 288)).toBe(250);
  });
});
