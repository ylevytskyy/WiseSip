// A fake of the native module WiseSipExpo (the system boundary), driven through the module's own JS (`createPhone`), as
// platforms/expo/wisesip-expo/src/__tests__/messages.test.ts does. Every command is recorded; a result or a rejection can be
// scripted per command; `emit` sends a native event.
import { createPhone, type NativeEvents, type NativeWiseSip, type NativeWiseSipMessaging } from 'wisesip-expo/src/phone';
import type { WiseSipMessaging, WiseSipPhone } from 'wisesip-expo/src/types';

type Listener = (payload: unknown) => void;
type Name = keyof NativeWiseSip | keyof NativeWiseSipMessaging;

export class FakeNative {
  /** `[command, arguments]`, in order. */
  calls: [string, unknown[]][] = [];
  /** What a command resolves with (absent: undefined); a function is called with the arguments. */
  results = new Map<string, unknown>();
  /** What a command rejects with, once set. */
  rejections = new Map<string, unknown>();
  private listeners = new Map<string, Set<Listener>>();
  readonly phone: WiseSipPhone & WiseSipMessaging;

  constructor() {
    const names: Name[] = [
      'createAccounts', 'stop', 'list', 'add', 'remove', 'calls', 'startCall', 'answer', 'decline', 'hangUp', 'hold', 'resume',
      'sendDtmf', 'merge', 'split', 'focus', 'setMuted', 'setCameraEnabled', 'stats', 'addWithEndToEnd', 'sendText',
      'acceptIdentity', 'rejectIdentity', 'safetyNumber', 'forgetEndToEnd',
    ];
    const native: Record<string, unknown> = {
      addListener: (name: string, listener: Listener) => {
        if (!this.listeners.has(name)) this.listeners.set(name, new Set());
        this.listeners.get(name)!.add(listener);
        return { remove: () => void this.listeners.get(name)!.delete(listener) };
      },
    };
    for (const name of names) {
      native[name] = async (...args: unknown[]) => {
        this.calls.push([name, args]);
        if (this.rejections.has(name)) throw this.rejections.get(name);
        const result = this.results.get(name);
        return typeof result === 'function' ? (result as (...a: unknown[]) => unknown)(...args) : result;
      };
    }
    this.phone = createPhone(native as unknown as NativeWiseSip & NativeWiseSipMessaging);
  }

  emit<K extends keyof NativeEvents>(name: K, payload: NativeEvents[K]): void {
    this.listeners.get(name)?.forEach((listener) => listener(payload));
  }

  /** The commands named `name`, by their arguments. */
  argsOf(name: Name): unknown[][] {
    return this.calls.filter(([n]) => n === name).map(([, args]) => args);
  }

  /** A native error as Expo passes it: only `code` and `message`. */
  static refusal(code: string): Error {
    return Object.assign(new Error(code), { code });
  }
}
