import { formatClock } from '../clock';

describe('formatClock', () => {
  it('shows minutes and seconds under an hour', () => {
    expect(formatClock(3)).toBe('0:03');
    expect(formatClock(754)).toBe('12:34');
  });
  it('adds hours from one hour on', () => {
    expect(formatClock(3725)).toBe('1:02:05');
  });
});
