// What the app's start needs from its platform (src/phone/index.ts on iOS and Android, index.web.ts on the web).
import type { CAFiles } from '../kit/accountService';
import type { PickedFile } from '../kit/caImport';
import type { LaunchOptions } from '../kit/launchOptions';
import type { Secrets } from '../kit/secrets';
import type { MessengerPhone } from '../live/liveAccounts';
import type { SimulatedPhone } from './simulated';

export interface PlatformServices {
  phone: MessengerPhone;
  /** The same phone when it is the simulated one (the web build), for the automation's far-end hook; else null. */
  simulated: SimulatedPhone | null;
  secrets: Secrets;
  /** The native E2E store's and the secure store's namespace (`secureStoreService`). */
  namespace: string;
  dataDirectory: string;
  /** The profiles' CA files; `import` lets the account editor add one. */
  caFiles?: CAFiles & { import?(source: PickedFile): Promise<string> };
  /** Stores the launch's CA (`ca-file` copied, `ca-pem` written) with the profiles' CA files; its stored name. */
  importCA?: (launch: LaunchOptions) => Promise<string | null>;
}

/**
 * Whether this build honours launch options: a development build, or one made with EXPO_PUBLIC_WISESIP_AUTOMATION=1 (the
 * softphone's rule). Read as `process.env.EXPO_PUBLIC_WISESIP_AUTOMATION` so Metro inlines it at build time.
 */
export function automationAllowed(
  build: { dev: boolean; flag: string | undefined } = { dev: __DEV__, flag: process.env.EXPO_PUBLIC_WISESIP_AUTOMATION },
): boolean {
  return build.dev || build.flag === '1';
}
