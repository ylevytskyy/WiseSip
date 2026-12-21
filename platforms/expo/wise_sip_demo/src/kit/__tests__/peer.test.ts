import { CallClock, Peer } from '../peer';

describe('CallClock', () => {
  it('minutes and hours', () => {
    expect(CallClock.format(0)).toBe('0:00');
    expect(CallClock.format(3.9)).toBe('0:03');
    expect(CallClock.format(65)).toBe('1:05');
    expect(CallClock.format(3723)).toBe('1:02:03');
    expect(CallClock.format(-4)).toBe('0:00');
  });
});

describe('Peer', () => {
  it('reads a SIP From value without scheme and parameters', () => {
    const p = new Peer('sip:1173@172.20.0.2');
    expect(p.name).toBe('1173');
    expect(p.address).toBe('1173@172.20.0.2');
  });

  it('prefers the display name and takes two initials', () => {
    const p = new Peer('"Bob Marley" <sip:bob@example.com:5060;transport=tcp>');
    expect(p.name).toBe('Bob Marley');
    expect(p.address).toBe('bob@example.com');
    expect(p.initials).toBe('BM');
  });

  it('keeps a bare number and gives it no initials', () => {
    const p = new Peer('1003');
    expect(p.name).toBe('1003');
    expect(p.address).toBe('1003');
    expect(p.initials).toBe('');
  });

  it('names an empty value Unknown', () => {
    expect(new Peer('').name).toBe('Unknown');
  });

  // Swift PeerTests, in order.
  it('a bare number is its own name', () => {
    const p = new Peer('1003');
    expect(p.name).toBe('1003');
    expect(p.address).toBe('1003');
    expect(p.initials).toBe('');
  });

  it('a sip uri gives user and host without port or parameters', () => {
    const p = new Peer('sip:1001@192.168.1.10:5070;transport=udp');
    expect(p.name).toBe('1001');
    expect(p.address).toBe('1001@192.168.1.10');
  });

  it('a display name wins over the user', () => {
    const p = new Peer('"Alice Cooper" <sip:alice@example.org>;tag=abc');
    expect(p.name).toBe('Alice Cooper');
    expect(p.address).toBe('alice@example.org');
    expect(p.initials).toBe('AC');
  });

  it('an unquoted display name and angle brackets', () => {
    const p = new Peer('Bob <sips:bob@example.org?subject=x>');
    expect(p.name).toBe('Bob');
    expect(p.address).toBe('bob@example.org');
    expect(p.initials).toBe('B');
  });

  it('a uri without user is named by its host', () => {
    const p = new Peer('<sip:pbx.example.org>');
    expect(p.name).toBe('pbx.example.org');
    expect(p.address).toBe('pbx.example.org');
  });

  it('an IPv6 host keeps its brackets and loses its port', () => {
    expect(new Peer('sip:a@[2001:db8::1]:5060').address).toBe('a@[2001:db8::1]');
    expect(new Peer('sip:a@[2001:db8::1]').address).toBe('a@[2001:db8::1]');
  });

  it('the hue is stable and in range', () => {
    const a = new Peer('sip:1001@host');
    const b = new Peer('sip:1001@host');
    const c = new Peer('sip:1003@host');
    expect(a.hue).toBe(b.hue);
    expect(a.hue).not.toBe(c.hue);
    expect(a.hue).toBeGreaterThanOrEqual(0);
    expect(a.hue).toBeLessThan(1);
    expect(new Peer('1003').hue).toBe(c.hue);
    // Neighbouring numbers must not look alike.
    expect(Math.abs(new Peer('1001').hue - new Peer('1003').hue)).toBeGreaterThan(0.05);
    expect(Math.abs(new Peer('1001').hue - new Peer('1002').hue)).toBeGreaterThan(0.05);
  });

  it('empty text does not crash', () => {
    expect(new Peer('  ').name).toBe('Unknown');
  });
});
