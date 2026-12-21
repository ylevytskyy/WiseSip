/** Ported from the Swift CallClock (Peer.swift). */
export const CallClock = {
  /** `m:ss`, or `h:mm:ss` from one hour on. */
  format(seconds: number): string {
    const total = Math.trunc(Math.max(0, seconds));
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    const ss = s < 10 ? `0${s}` : `${s}`;
    if (h === 0) return `${m}:${ss}`;
    return `${h}:${m < 10 ? `0${m}` : m}:${ss}`;
  },
};

/** The far end of a call as the UI names it; ported from the Swift Peer (WiseSipDemoKit/Peer.swift). */
export class Peer {
  readonly name: string;
  readonly address: string;

  constructor(raw: string) {
    const text = raw.trim();
    let display = '';
    let uri = text;
    const open = text.indexOf('<');
    if (open >= 0) {
      display = text.slice(0, open).trim().replace(/^"+|"+$/g, '');
      const rest = text.slice(open + 1);
      const close = rest.indexOf('>');
      uri = close >= 0 ? rest.slice(0, close) : rest;
    }
    for (const scheme of ['sips:', 'sip:', 'tel:']) {
      if (uri.toLowerCase().startsWith(scheme)) {
        uri = uri.slice(scheme.length);
        break;
      }
    }
    const cut = uri.search(/[;?]/);
    if (cut >= 0) uri = uri.slice(0, cut);
    let user = '';
    let host = uri;
    const at = uri.lastIndexOf('@');
    if (at >= 0) {
      user = uri.slice(0, at);
      host = uri.slice(at + 1);
    }
    if (host.startsWith('[') && host.includes(']')) {
      host = host.slice(0, host.indexOf(']') + 1);
    } else {
      const colon = host.lastIndexOf(':');
      if (colon >= 0 && host.indexOf(':') === colon) host = host.slice(0, colon);
    }
    this.address = user === '' ? host : user + '@' + host;
    this.name = display !== '' ? display : user !== '' ? user : host !== '' ? host : 'Unknown';
  }

  /** Up to two letters for an avatar; empty when the name has no letters (a number). */
  get initials(): string {
    const words = this.name.split(/[^\p{L}\p{N}]+/u).filter((w) => w !== '');
    return words
      .map((w) => Array.from(w)[0])
      .filter((c) => /\p{L}/u.test(c))
      .slice(0, 2)
      .join('')
      .toUpperCase();
  }

  /** A colour for the avatar, the same on every run: 0 up to 1 (FNV-1a over the user part, as the Swift one). */
  get hue(): number {
    const user = this.address.split('@')[0];
    const mask = (1n << 64n) - 1n;
    let hash = 0xcbf29ce484222325n;
    for (const byte of new TextEncoder().encode(user)) hash = ((hash ^ BigInt(byte)) * 0x00000100000001b3n) & mask;
    hash = ((hash ^ (hash >> 29n)) * 0x9e3779b97f4a7c15n) & mask;
    return Number(hash >> 40n) / (1 << 24);
  }
}
