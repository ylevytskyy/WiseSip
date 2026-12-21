/** Why an answered call ended. */
export type EndReason = 'localHangUp' | 'remoteHangUp' | 'other';

/**
 * What happened to the phone or to a call, as the sample's status, history and event log tell it. The app builds
 * these from what the phone reports; they are not the SDK's.
 */
export type PhoneEvent =
  | { kind: 'registered'; expires: number }
  | { kind: 'registrationFailed'; status: number | null; reason: string }
  | { kind: 'registrationLost'; reason: string }
  | { kind: 'calling'; target: string; video: boolean }
  | { kind: 'ringing' }
  | { kind: 'incoming'; from: string; video: boolean }
  | { kind: 'answered'; video: boolean }
  | { kind: 'held' }
  | { kind: 'resumed' }
  | { kind: 'remoteHold' }
  | { kind: 'remoteResume' }
  | { kind: 'holdFailed'; status: number }
  | { kind: 'cancelled'; from: string }
  | { kind: 'failed'; status: number | null; reason: string }
  | { kind: 'ended'; reason: EndReason; report: string }
  | { kind: 'stopped' }
  | { kind: 'unknown'; /** Swift's `kind` payload. */ code: number; status: number; text: string };
