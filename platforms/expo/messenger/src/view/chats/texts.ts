// The words for the conversation's texts (Swift `LocalizedText` in ConversationView.swift).
import { failure, type Text } from '../../kit/conversation';
import type { ChatMessage } from '../../kit/models';
import { getLanguage, type L10nKey, t } from '../../l10n/strings';

/** A table key in the current language, a raw text as it is. */
export function textString(text: Text): string {
  switch (text.kind) {
    case 'key':
      return t(text.key as L10nKey);
    case 'keyCount':
      return t(text.key as L10nKey, text.count);
    case 'raw':
      return text.text;
  }
}

/**
 * Why a failed message failed, in words; null when it did not fail. `appQuit` (the app quit while it was sending) shows
 * Swift AccountService.quitBeforeOutcome as it is, in every language, as Swift does.
 */
export function failureString(message: ChatMessage): string | null {
  const text = failure(message);
  if (text === null) return null;
  if (text.kind === 'raw' && text.text === 'appQuit') return 'the app quit before the outcome';
  return textString(text);
}

/** The locale the dates and times are written in: Ukrainian when the app speaks it, else the device's. */
export function appLocale(): string | undefined {
  return getLanguage() === 'uk' ? 'uk-UA' : undefined;
}

/** A message's time (Swift `Text(date, style: .time)`). */
export function timeString(ms: number): string {
  return new Intl.DateTimeFormat(appLocale(), { timeStyle: 'short' }).format(ms);
}

/** A day separator (Swift `.dateTime.day().month().year()`, "12 Dec 2026"). */
export function dayString(ms: number): string {
  return new Intl.DateTimeFormat(appLocale(), { day: 'numeric', month: 'short', year: 'numeric' }).format(ms);
}
