// The words the conversation shows for a `Conversation.Text` and a failed message (src/view/chats/texts.ts).
import { newMessage, type ChatMessage } from '../../../kit/models';
import { setLanguage } from '../../../l10n/strings';
import { failureString, textString } from '../texts';

const failed = (reason: string): ChatMessage => ({
  ...newMessage({ outgoing: true, text: 'hi', date: 0, state: 'failed', failureReason: reason }),
  id: 1,
  chatId: 1,
});

afterEach(() => setLanguage('en'));

describe('texts', () => {
  it('a table key is said in the current language', () => {
    setLanguage('uk');
    expect(textString({ kind: 'key', key: 'conv.unencrypted' })).toBe('Не зашифровано');
  });

  it('a count key gets its count', () => {
    expect(textString({ kind: 'keyCount', key: 'chat.undecryptable.many', count: 3 })).toBe('Could not decrypt 3 messages');
  });

  it('a raw text is shown as it is', () => {
    expect(textString({ kind: 'raw', text: 'Temporarily Unavailable' })).toBe('Temporarily Unavailable');
  });

  it('a send refusal is said in words', () => {
    expect(failureString(failed('keyChangePending'))).toBe("The contact's key changed. Decide first.");
  });

  it('a message the app quit on says so in Swift AccountService.quitBeforeOutcome words', () => {
    expect(failureString(failed('appQuit'))).toBe('the app quit before the outcome');
  });

  it('a message that did not fail has no failure text', () => {
    expect(failureString({ ...failed('x'), stateRaw: 'sent' })).toBeNull();
  });
});
