// The platform half of the app's start on the web: the simulated phone (no Core, no network), the launch options from
// the page's query, passwords in memory. iOS and Android use index.ts (the native module).
//
// The automation hook: in a build that honours launch options, `window.wisesipMessenger.phone` is the simulated phone,
// so a test plays the far end (`receiveText`, `rekey`, `undecryptable`, `ring`; src/phone/simulated.ts).
import type { Platform as KeyPlatform } from '../kit/conversation';
import { type LaunchOptions, parseLaunchQuery, secureStoreService } from '../kit/launchOptions';
import type { MessageId, PhoneId } from 'wisesip-expo/src/types';
import { MemorySecrets } from '../kit/secrets';
import { automationAllowed, type PlatformServices } from './platform';
import { SimulatedPhone } from './simulated';

export { automationAllowed, type PlatformServices };

/** What Return does in the composer here: a browser has a hardware keyboard, so Return sends (Shift-Return adds a line). */
export const keyPlatform: KeyPlatform = 'macOS';

/** The launch options of the page's query; ignored unless the build honours them. Throws `LaunchOptionsError`. */
export async function readLaunch(automation: boolean = automationAllowed()): Promise<LaunchOptions> {
  return parseLaunchQuery(typeof window === 'undefined' ? '' : window.location.search, automation);
}

/**
 * The simulated phone as the web shows it: the network takes `sendDelayMs` to accept a text, so its "sending" mark is
 * seen before "sent" and "delivered" (the simulator itself accepts at once).
 */
class WebPhone extends SimulatedPhone {
  constructor(private readonly sendDelayMs: number) {
    super({ registerDelayMs: 300, deliverDelayMs: 1200, ringDelayMs: 800, answerDelayMs: 2000 });
  }

  override async sendText(phone: PhoneId, to: string, text: string): Promise<MessageId> {
    await new Promise((resolve) => setTimeout(resolve, this.sendDelayMs));
    return super.sendText(phone, to, text);
  }
}

export function platformServices(launch: LaunchOptions, automation: boolean = automationAllowed()): PlatformServices {
  const phone = new WebPhone(800);
  if (automation && typeof window !== 'undefined') {
    (window as unknown as { wisesipMessenger?: { phone: SimulatedPhone } }).wisesipMessenger = { phone };
  }
  return {
    phone,
    simulated: phone,
    secrets: new MemorySecrets(),
    namespace: secureStoreService(launch),
    dataDirectory: launch.dataDir ?? '/web',
  };
}
