// The words Settings shows for an account's status (Swift SettingsView `statusKey`) and, new, why a failed one failed.
import type { RegistrationState } from '../../kit/appEvent';
import { type L10nKey, t } from '../../l10n/strings';

const statusKeys: Record<RegistrationState['kind'], L10nKey> = {
  registering: 'settings.status.registering',
  registered: 'settings.status.registered',
  failed: 'settings.status.failed',
  stopped: 'settings.status.stopped',
};

/** The status word of an account. */
export function statusWord(state: RegistrationState): string {
  return t(statusKeys[state.kind]);
}

/**
 * The app's own reasons (`AccountFailureReason`): Swift AccountService's English sentences, word for word. Swift shows
 * them as they are, in every language, so they are not table keys.
 */
const appReasons: Record<string, string> = {
  noPassword: 'no password',
  stateSaveFailed:
    'the end-to-end state could not be saved; the next start uses a new identity and your contacts will see a key change',
  stateUnreadable:
    'the end-to-end state file could not be read; the account is stopped and the file is kept. Try starting it again',
};

/** The SDK's codes that the tables name, said in words; any other reason (a server's text) is shown as it came. */
const reasonKeys: Record<string, L10nKey> = {
  stopped: 'failure.phoneStopped',
  notRegistered: 'failure.notRegistered',
  timeout: 'failure.timeout',
};

/** Why a failed account failed, in words; null for any other status. */
export function statusReasonText(state: RegistrationState): string | null {
  if (state.kind !== 'failed') return null;
  if (Object.hasOwn(appReasons, state.reason)) return appReasons[state.reason];
  return Object.hasOwn(reasonKeys, state.reason) ? t(reasonKeys[state.reason]) : state.reason;
}
