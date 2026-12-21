// The words Settings shows for an account's status and why it failed (src/view/settings/texts.ts).
import { setLanguage } from '../../../l10n/strings';
import { statusReasonText, statusWord } from '../texts';

afterEach(() => setLanguage('en'));

describe('settings texts', () => {
  it('each status has its word', () => {
    expect(statusWord({ kind: 'registering' })).toBe('Registering');
    expect(statusWord({ kind: 'registered' })).toBe('Registered');
    expect(statusWord({ kind: 'failed', reason: 'x' })).toBe('Failed');
    expect(statusWord({ kind: 'stopped' })).toBe('Stopped');
  });

  it('the status word is said in the current language', () => {
    setLanguage('uk');
    expect(statusWord({ kind: 'stopped' })).not.toBe('Stopped');
  });

  it('only a failed status has a reason', () => {
    expect(statusReasonText({ kind: 'registered' })).toBeNull();
    expect(statusReasonText({ kind: 'stopped' })).toBeNull();
  });

  // The app's own reasons are Swift AccountService's English sentences, word for word (Swift shows them as they are).
  it('a missing password says so, as Swift does', () => {
    expect(statusReasonText({ kind: 'failed', reason: 'noPassword' })).toBe('no password');
  });

  it('a failed state save warns of the new identity, as Swift does', () => {
    expect(statusReasonText({ kind: 'failed', reason: 'stateSaveFailed' })).toBe(
      'the end-to-end state could not be saved; the next start uses a new identity and your contacts will see a key change',
    );
  });

  it('an unreadable state says the file is kept, as Swift does', () => {
    expect(statusReasonText({ kind: 'failed', reason: 'stateUnreadable' })).toBe(
      'the end-to-end state file could not be read; the account is stopped and the file is kept. Try starting it again',
    );
  });

  it('a reason of the SDK that the tables name is said in words, any other as it came', () => {
    expect(statusReasonText({ kind: 'failed', reason: 'notRegistered' })).toBe('The account is not connected yet');
    expect(statusReasonText({ kind: 'failed', reason: 'timeout' })).toBe('No answer from the server');
    expect(statusReasonText({ kind: 'failed', reason: '403 Forbidden' })).toBe('403 Forbidden');
  });

  it('an app reason stays in English in Ukrainian too, as Swift has no translation of it', () => {
    setLanguage('uk');
    expect(statusReasonText({ kind: 'failed', reason: 'noPassword' })).toBe('no password');
  });
});
