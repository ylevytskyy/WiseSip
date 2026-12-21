// Port of `AutomationLine` in platforms/swift/Examples/Messenger/Sources/MessengerKit/Automation/LaunchOptions.swift: the
// lines the app prints in an automated run, of the same shapes (the gate greps both apps' lines the same way). A text is
// shown as its UTF-8 length and the first 12 hex digits of its SHA-256, never as itself. Hermes has no crypto module and
// the app takes no new dependency, so the SHA-256 (FIPS 180-4) is written here.

/** The UTF-8 bytes of `text`; a lone surrogate becomes U+FFFD, as Swift's `String.utf8` would carry it. */
export function utf8Bytes(text: string): number[] {
  const bytes: number[] = [];
  for (let i = 0; i < text.length; i += 1) {
    let code = text.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff) {
      const next = i + 1 < text.length ? text.charCodeAt(i + 1) : 0;
      if (next >= 0xdc00 && next <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        i += 1;
      } else {
        code = 0xfffd;
      }
    } else if (code >= 0xdc00 && code <= 0xdfff) {
      code = 0xfffd;
    }
    if (code < 0x80) bytes.push(code);
    else if (code < 0x800) bytes.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
    else if (code < 0x10000) bytes.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
    else bytes.push(0xf0 | (code >> 18), 0x80 | ((code >> 12) & 0x3f), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
  }
  return bytes;
}

const K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const rotr = (x: number, n: number): number => (x >>> n) | (x << (32 - n));

/** The SHA-256 of the UTF-8 bytes of `text`, as 64 lowercase hex digits. */
export function sha256Hex(text: string): string {
  const data = utf8Bytes(text);
  const bitLength = data.length * 8;
  data.push(0x80);
  while (data.length % 64 !== 56) data.push(0);
  // The length in bits, big-endian in 64 bits (a text never nears 2^53 bits).
  const high = Math.floor(bitLength / 0x100000000);
  data.push((high >>> 24) & 0xff, (high >>> 16) & 0xff, (high >>> 8) & 0xff, high & 0xff);
  data.push((bitLength >>> 24) & 0xff, (bitLength >>> 16) & 0xff, (bitLength >>> 8) & 0xff, bitLength & 0xff);

  const h = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
  const w = new Array<number>(64);
  for (let block = 0; block < data.length; block += 64) {
    for (let t = 0; t < 16; t += 1) {
      const i = block + t * 4;
      w[t] = ((data[i] << 24) | (data[i + 1] << 16) | (data[i + 2] << 8) | data[i + 3]) | 0;
    }
    for (let t = 16; t < 64; t += 1) {
      const s0 = rotr(w[t - 15], 7) ^ rotr(w[t - 15], 18) ^ (w[t - 15] >>> 3);
      const s1 = rotr(w[t - 2], 17) ^ rotr(w[t - 2], 19) ^ (w[t - 2] >>> 10);
      w[t] = (w[t - 16] + s0 + w[t - 7] + s1) | 0;
    }
    let [a, b, c, d, e, f, g, hh] = h;
    for (let t = 0; t < 64; t += 1) {
      const t1 = (hh + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & f) ^ (~e & g)) + K[t] + w[t]) | 0;
      const t2 = ((rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) | 0;
      hh = g;
      g = f;
      f = e;
      e = (d + t1) | 0;
      d = c;
      c = b;
      b = a;
      a = (t1 + t2) | 0;
    }
    h[0] = (h[0] + a) | 0;
    h[1] = (h[1] + b) | 0;
    h[2] = (h[2] + c) | 0;
    h[3] = (h[3] + d) | 0;
    h[4] = (h[4] + e) | 0;
    h[5] = (h[5] + f) | 0;
    h[6] = (h[6] + g) | 0;
    h[7] = (h[7] + hh) | 0;
  }
  return h.map((word) => (word >>> 0).toString(16).padStart(8, '0')).join('');
}

const oneLine = (text: string): string => text.replace(/[\n\r]/g, ' ');

/** Swift `AutomationLine`. Message ids are the SDK's `MessageId` (a decimal string). */
export const AutomationLine = {
  /** `len=<UTF-8 bytes> sha=<first 12 hex digits of the SHA-256>`. */
  fingerprint(text: string): string {
    return `len=${utf8Bytes(text).length} sha=${sha256Hex(text).slice(0, 12)}`;
  },
  /** The runner has begun, before any account work: the gate times the launch and the registration apart. */
  started(user: string | null | undefined): string {
    return 'MESSENGER started' + (user ? ` ${user}` : '');
  },
  registered(user: string): string {
    return `MESSENGER registered ${user}`;
  },
  sent(id: string, text: string): string {
    return `MESSENGER sent ${id} ${AutomationLine.fingerprint(text)}`;
  },
  sendFailed(reason: string): string {
    return `MESSENGER send-failed ${oneLine(reason)}`;
  },
  delivered(id: string): string {
    return `MESSENGER delivered ${id}`;
  },
  received(from: string, encrypted: boolean, text: string): string {
    return `MESSENGER received from=${from} encrypted=${encrypted ? 1 : 0} ${AutomationLine.fingerprint(text)}`;
  },
  keyChanged(peer: string): string {
    return `MESSENGER key-changed ${peer}`;
  },
  banner(peer: string, count: number): string {
    return `MESSENGER banner ${peer} count=${count}`;
  },
  call(phase: string, video: boolean): string {
    return `MESSENGER call ${phase} video=${video ? 1 : 0}`;
  },
  /** A screen the app shows that the gate waits for (`incoming-call`, `ended-call`, `ended-call-gone`). */
  screen(name: string): string {
    return `MESSENGER screen ${name}`;
  },
  /** The chats the store holds (the restart gate compares it across a relaunch; Swift has no such line). */
  chatsCount(count: number): string {
    return `MESSENGER chats count=${count}`;
  },
  videoDecoded(count: number): string {
    return `MESSENGER video decoded=${count}`;
  },
};
