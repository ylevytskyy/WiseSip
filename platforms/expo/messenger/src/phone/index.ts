// The platform half of the app's start on iOS and Android: the native module `wisesip-expo` as the phone, the launch
// options from the deep link and the iOS launch arguments, passwords in expo-secure-store and the data in the app's
// documents. The web build uses index.web.ts (the simulated phone) instead.
import { Directory, File, Paths } from 'expo-file-system';
import { Linking, Platform, Settings } from 'react-native';

import { CADirectory } from '../kit/caImport';
import { type LaunchOptions, parseNativeLaunch, secureStoreService } from '../kit/launchOptions';
import { SecureStoreSecrets } from '../kit/secrets';
import type { Platform as KeyPlatform } from '../kit/conversation';
import type { MessengerPhone } from '../live/liveAccounts';
import { automationAllowed, type PlatformServices } from './platform';

export { automationAllowed, type PlatformServices };

/** What Return does in the composer here: a touch keyboard adds a line (the button sends). */
export const keyPlatform: KeyPlatform = 'iOS';

/** The iOS launch arguments (`-name value`, NSUserDefaults' argument domain); Android launches by deep link. */
function launchArgument(name: string): string | undefined {
  try {
    const value = Platform.OS === 'ios' ? (Settings.get(name) as unknown) : undefined;
    return typeof value === 'string' ? value : undefined;
  } catch {
    return undefined;
  }
}

/** The launch options of this run; a build without automation never reads the link or the arguments. Throws `LaunchOptionsError`. */
export async function readLaunch(automation: boolean = automationAllowed()): Promise<LaunchOptions> {
  const url = automation ? ((await Linking.getInitialURL()) ?? null) : null;
  return parseNativeLaunch(url, launchArgument, automation);
}

/** The native module, loaded only here (it exists on iOS and Android only). */
function loadNativePhone(): MessengerPhone {
  // eslint-disable-next-line @typescript-eslint/no-require-imports -- the native module exists on iOS and Android only
  return (require('wisesip-expo') as { default: MessengerPhone }).default;
}

export function platformServices(launch: LaunchOptions): PlatformServices {
  const data = launch.dataDir !== undefined
    ? new Directory(launch.dataDir.startsWith('file://') ? launch.dataDir : `file://${launch.dataDir}`)
    : new Directory(Paths.document, 'WiseSipMessenger');
  if (!data.exists) data.create({ intermediates: true, idempotent: true });
  const namespace = secureStoreService(launch);
  const caFiles = new CADirectory(new Directory(data, 'ca').uri);
  return {
    phone: loadNativePhone(),
    simulated: null,
    secrets: new SecureStoreSecrets(namespace),
    namespace,
    dataDirectory: data.uri,
    caFiles,
    importCA: (options) => importLaunchCA(options, caFiles),
  };
}

const fileUri = (path: string): string => (path.startsWith('file://') ? path : `file://${path}`);

/**
 * The launch's CA into the profiles' CA files: `ca-file` (a path on the device) copied, else `ca-pem` (base64: the
 * emulator cannot read a host path) written as `launch-ca.pem` and copied. Null when the launch names none.
 */
async function importLaunchCA(options: LaunchOptions, caFiles: CADirectory): Promise<string | null> {
  if (options.caFile !== undefined) return caFiles.import({ uri: fileUri(options.caFile) });
  if (options.caPem === undefined) return null;
  const pem = new File(Paths.cache, 'launch-ca.pem');
  if (pem.exists) pem.delete();
  pem.create();
  pem.write(atob(options.caPem));
  return caFiles.import({ uri: pem.uri, name: 'launch-ca.pem' });
}
