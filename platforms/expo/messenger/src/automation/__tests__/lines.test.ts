// Port of the AutomationLine cases of platforms/swift/Examples/Messenger/Tests/MessengerKitTests/LaunchOptionsTests.swift
// (case names kept), plus the pure SHA-256 the lines hash a text with (Hermes has no crypto module). The expected digests
// are FIPS 180-2 examples or were computed with node's crypto (`createHash('sha256')`) when the test was written.
import { AutomationLine, sha256Hex } from '../lines';

describe('AutomationLine', () => {
  it('aTextIsShownAsLengthAndHash', () => {
    expect(AutomationLine.fingerprint('abc')).toBe('len=3 sha=ba7816bf8f01');
    expect(AutomationLine.fingerprint('')).toBe('len=0 sha=e3b0c44298fc');
  });

  it('theLengthIsInBytesNotCharacters', () => {
    expect(AutomationLine.fingerprint('Привіт 👋').startsWith('len=17 ')).toBe(true);
  });

  it('linesHaveTheDocumentedShape', () => {
    expect(AutomationLine.started('1212')).toBe('MESSENGER started 1212');
    expect(AutomationLine.started(null)).toBe('MESSENGER started');
    expect(AutomationLine.registered('1211')).toBe('MESSENGER registered 1211');
    expect(AutomationLine.sent('7', 'abc')).toBe('MESSENGER sent 7 len=3 sha=ba7816bf8f01');
    expect(AutomationLine.sendFailed('keyChangePending')).toBe('MESSENGER send-failed keyChangePending');
    expect(AutomationLine.delivered('7')).toBe('MESSENGER delivered 7');
    expect(AutomationLine.received('1212', true, 'abc')).toBe('MESSENGER received from=1212 encrypted=1 len=3 sha=ba7816bf8f01');
    expect(AutomationLine.received('1212', false, '')).toBe('MESSENGER received from=1212 encrypted=0 len=0 sha=e3b0c44298fc');
    expect(AutomationLine.keyChanged('1212')).toBe('MESSENGER key-changed 1212');
    expect(AutomationLine.banner('1212', 1)).toBe('MESSENGER banner 1212 count=1');
    expect(AutomationLine.call('active', true)).toBe('MESSENGER call active video=1');
    expect(AutomationLine.call('ended', false)).toBe('MESSENGER call ended video=0');
    expect(AutomationLine.videoDecoded(30)).toBe('MESSENGER video decoded=30');
    expect(AutomationLine.screen('incoming-call')).toBe('MESSENGER screen incoming-call');
  });

  it('aFailureReasonNeverBreaksTheLine', () => {
    expect(AutomationLine.sendFailed('a\nb\r c')).toBe('MESSENGER send-failed a b  c');
  });
});

describe('sha256Hex', () => {
  it('hashes the empty text and "abc" as FIPS 180-2 gives them', () => {
    expect(sha256Hex('')).toBe('e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
    expect(sha256Hex('abc')).toBe('ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
  });

  it('hashes a two-block input', () => {
    expect(sha256Hex('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq'))
      .toBe('248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1');
  });

  it('pads at the block edges: 55, 56 and 64 bytes', () => {
    expect(sha256Hex('x'.repeat(55))).toBe('d5e285683cd4efc02d021a5c62014694958901005d6f71e89e0989fac77e4072');
    expect(sha256Hex('x'.repeat(56))).toBe('04c26261370ee7541549d16dee320c723e3fd14671e66a099afe0a377c16888e');
    expect(sha256Hex('x'.repeat(64))).toBe('7ce100971f64e7001e8fe5a51973ecdfe1ced42befe7ee8d5fd6219506b5393c');
  });

  it('hashes a long input over many blocks', () => {
    expect(sha256Hex('a'.repeat(1000))).toBe('41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3');
  });

  it('hashes the UTF-8 bytes of Ukrainian text and an emoji', () => {
    expect(sha256Hex('Привіт 👋')).toBe('adb42b61bba32974d730b7aa8c31b5f6b1e14e09a3f11244e7296ef070cd1312');
  });
});
