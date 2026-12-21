// The call screens' words: the Swift WiseSipUI package's table (platforms/swift/Sources/WiseSipUI/Resources), which the
// Swift Messenger's call screens show. The app's own tables are generated from the Messenger's four tables only, so this
// copy lives beside the call screens; a test keeps it equal to the Swift files. And how an end and the clock are said
// (Swift `CallView.text(for:)`, `CallView.clock`).
import type { CallEnd, CallEndKind } from 'wisesip-expo/src/types';

import { getLanguage } from '../../l10n/strings';

const en = {
  "call.mute": "Mute",
  "call.unmute": "Unmute",
  "call.start_video": "Start video",
  "call.stop_video": "Stop video",
  "call.hold": "Hold",
  "call.resume": "Resume",
  "call.keypad": "Keypad",
  "call.end": "End",
  "call.key": "Key %@",
  "call.status.calling": "Calling…",
  "call.status.ringing": "Ringing…",
  "call.status.incoming": "Incoming call",
  "call.status.on_hold": "On hold",
  "call.status.held_remote": "Held by the other side",
  "call.end.local_hangup": "You ended the call",
  "call.end.remote_hangup": "The other side ended the call",
  "call.end.declined": "Declined",
  "call.end.busy": "Busy",
  "call.end.not_found": "Not found",
  "call.end.rejected": "Rejected",
  "call.end.rejected_status": "Rejected (%ld)",
  "call.end.no_answer": "No answer",
  "call.end.missed": "Missed",
  "call.end.cancelled": "Cancelled",
  "call.end.network": "Network error",
  "call.end.media": "Media error",
  "call.end.invalid_target": "Invalid number",
  "call.end.media_timeout": "No media",
  "call.end.session_expired": "Session expired",
  "call.end.no_ack": "No acknowledgement",
  "call.end.registration_lost": "Registration lost",
  "call.end.phone_stopped": "Phone stopped",
  "call.end.unknown": "Call ended",
  "call.error.wrong_state": "Not possible in this state of the call.",
  "call.error.no_such_call": "The call is over.",
  "call.error.stopped": "The phone is stopped.",
  "call.error.not_registered": "The phone is not registered.",
  "call.error.busy": "The phone is busy.",
  "call.error.refused": "The command was refused (%@).",
  "incoming.video": "Incoming video call",
  "incoming.audio": "Incoming call",
  "incoming.answer_video": "Answer with video",
  "incoming.answer": "Answer",
  "incoming.decline": "Decline",
  "preview.camera": "Your camera",
} as const;

export type CallTextKey = keyof typeof en;

export const WISESIP_UI: Record<'en' | 'uk', Record<CallTextKey, string>> = {
  en,
  uk: {
    "call.mute": "Вимкнути мікрофон",
    "call.unmute": "Увімкнути мікрофон",
    "call.start_video": "Увімкнути відео",
    "call.stop_video": "Вимкнути відео",
    "call.hold": "Утримати",
    "call.resume": "Продовжити",
    "call.keypad": "Клавіатура",
    "call.end": "Завершити",
    "call.key": "Клавіша %@",
    "call.status.calling": "Виклик…",
    "call.status.ringing": "Дзвінок…",
    "call.status.incoming": "Вхідний виклик",
    "call.status.on_hold": "На утриманні",
    "call.status.held_remote": "Співрозмовник поставив на утримання",
    "call.end.local_hangup": "Ви завершили виклик",
    "call.end.remote_hangup": "Співрозмовник завершив виклик",
    "call.end.declined": "Відхилено",
    "call.end.busy": "Зайнято",
    "call.end.not_found": "Не знайдено",
    "call.end.rejected": "Відхилено сервером",
    "call.end.rejected_status": "Відхилено сервером (%ld)",
    "call.end.no_answer": "Без відповіді",
    "call.end.missed": "Пропущений",
    "call.end.cancelled": "Скасовано",
    "call.end.network": "Помилка мережі",
    "call.end.media": "Помилка медіа",
    "call.end.invalid_target": "Недійсний номер",
    "call.end.media_timeout": "Немає медіа",
    "call.end.session_expired": "Сеанс завершився",
    "call.end.no_ack": "Немає підтвердження",
    "call.end.registration_lost": "Реєстрацію втрачено",
    "call.end.phone_stopped": "Телефон зупинено",
    "call.end.unknown": "Виклик завершено",
    "call.error.wrong_state": "Неможливо в цьому стані виклику.",
    "call.error.no_such_call": "Виклик завершено.",
    "call.error.stopped": "Телефон зупинено.",
    "call.error.not_registered": "Телефон не зареєстровано.",
    "call.error.busy": "Телефон зайнятий.",
    "call.error.refused": "Команду відхилено (%@).",
    "incoming.video": "Вхідний відеовиклик",
    "incoming.audio": "Вхідний виклик",
    "incoming.answer_video": "Відповісти з відео",
    "incoming.answer": "Відповісти",
    "incoming.decline": "Відхилити",
    "preview.camera": "Ваша камера",
  },
};

/** The text of `key` in the app's language; `%@` and `%ld` filled from the arguments in order. */
export function callText(key: CallTextKey, ...args: (string | number)[]): string {
  let next = 0;
  return WISESIP_UI[getLanguage()][key].replace(/%(@|ld)/g, (whole) => (next < args.length ? String(args[next++]) : whole));
}

const endKeys: Record<Exclude<CallEndKind, 'rejected' | 'unknown'>, CallTextKey> = {
  localHangup: 'call.end.local_hangup',
  remoteHangup: 'call.end.remote_hangup',
  declined: 'call.end.declined',
  localDeclined: 'call.end.declined',
  busy: 'call.end.busy',
  notFound: 'call.end.not_found',
  noAnswer: 'call.end.no_answer',
  missed: 'call.end.missed',
  cancelled: 'call.end.cancelled',
  network: 'call.end.network',
  media: 'call.end.media',
  invalidTarget: 'call.end.invalid_target',
  mediaTimeout: 'call.end.media_timeout',
  sessionExpired: 'call.end.session_expired',
  noAck: 'call.end.no_ack',
  registrationLost: 'call.end.registration_lost',
  phoneStopped: 'call.end.phone_stopped',
};

/** The kind of the end decides the text; the Core's reason only fills in for a kind the package does not know. */
export function endText(end: CallEnd): string {
  switch (end.kind) {
    case 'rejected':
      return end.sipStatus !== null ? callText('call.end.rejected_status', end.sipStatus) : callText('call.end.rejected');
    case 'unknown':
      return end.reason === '' ? callText('call.end.unknown') : end.reason;
    default:
      return callText(endKeys[end.kind]);
  }
}

/** `mm:ss` of an active call (Swift `CallView.clock`). */
export function callClock(seconds: number): string {
  const total = Math.max(0, Math.trunc(seconds));
  const two = (n: number) => String(n).padStart(2, '0');
  return `${two(Math.trunc(total / 60))}:${two(total % 60)}`;
}
