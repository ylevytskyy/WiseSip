import type { IconName } from '../design/icons';
import type { AccountRefusal } from '../kit/accountPolicy';
import type { AccountDraft, AccountProfile, AccountValidationError } from '../kit/accountProfile';
import type { L10nKey } from '../l10n/strings';

/**
 * Everything the sidebar, stage, inspector and incoming overlay show, as one plain value. PhoneModel (src/model/viewState.ts) supplies it;
 * later the ported PhoneModel produces it. Views only read it. Derived from the Swift PhoneModel, SidebarView, StageView,
 * InspectorView, CallTilesView and CallListView. Peers are raw strings (a dialled number or a SIP From value) that the views
 * pass to `Peer`; clock times are shown as given ("21:27:37"); durations are whole seconds.
 */

export type Transport = 'UDP' | 'TCP';

export type RegistrationState =
  | { kind: 'idle' }
  | { kind: 'registering' }
  | { kind: 'registered'; expires: number }
  | { kind: 'failed'; reason: string };

/** One switched-on account (Swift AccountSession) in list order. */
export interface AccountView {
  id: string;
  label: string;
  user: string;
  domain: string;
  port: number;
  transport: Transport;
  /** The second line of its card, as drawn ("1171 · UDP"). */
  subtitle: string;
  registration: RegistrationState;
  /** Clock time of the registration, for the account menu. */
  registeredAt?: string;
}

/** The form shown while nothing is registered (Swift SignInCard). */
export interface SignInView {
  user: string;
  password: string;
  server: string;
  portText: string;
  tcp: boolean;
  busy: boolean;
  canRegister: boolean;
  failure?: string;
  profiles: { id: string; label: string }[];
  selectedProfileId?: string;
  /** Accounts exist but none is switched on. */
  noneOn: boolean;
}

/** The editable fields of the sign-in form. */
export type SignInFields = Partial<Pick<SignInView, 'user' | 'password' | 'server' | 'portText' | 'tcp'>>;

/** One saved profile in the account editor's list (Swift AccountEditorView.profileRow). */
export interface EditorProfileView {
  id: string;
  /** The label, else `user@domain`. */
  label: string;
  /** "1171@127.0.0.1:5070 · UDP". */
  subtitle: string;
  /** The register switch. */
  on: boolean;
  registration: RegistrationState;
  /** The account of this profile is in a call: it cannot be saved, deleted or switched off. */
  busy: boolean;
  canModify: boolean;
  profile: AccountProfile;
}

/** The account editor sheet while it is open; the draft, the selection and the errors are the sheet's own. */
export interface AccountEditorView {
  /** Launched with account flags: the saved profiles cannot be changed. */
  ephemeral: boolean;
  profiles: EditorProfileView[];
}

/** Why a save did not produce a saved profile (Swift AccountSaveError). */
export type AccountSaveError =
  | { kind: 'invalid'; errors: AccountValidationError[] }
  | { kind: 'refused'; reason: AccountRefusal }
  | { kind: 'storage' };

export type SaveResult = { ok: true; profile: AccountProfile } | { ok: false; error: AccountSaveError };

export interface DialerView {
  target: string;
  /** DTMF digits sent in this call. */
  sentDigits: string;
  /** The account the dialer calls from; the picker shows with two or more accounts. */
  fromAccountId?: string;
  canCall: boolean;
  /** Test pattern and tone (true) or camera and microphone (false). */
  syntheticSource: boolean;
  canChangeSource: boolean;
}

export type CallOutcome =
  | { kind: 'answered'; seconds: number }
  | { kind: 'missed' }
  | { kind: 'declined' }
  | { kind: 'cancelled' }
  | { kind: 'failed'; why: string };

export type Direction = 'outgoing' | 'incoming';

export interface RecentView {
  id: number;
  peer: string;
  direction: Direction;
  video: boolean;
  /** Clock time the call started. */
  time: string;
  outcome: CallOutcome;
}

export type CallPhase = 'dialing' | 'ringingOut' | 'incoming' | 'active';
export type CallMode = 'idle' | 'private' | 'held' | 'merged';
export type CallAction = 'answer' | 'decline' | 'hold' | 'resume' | 'split' | 'hangUp';

/** One call of one account (Swift CallRow); `actions` is what the board allows for it. */
export interface CallRowView {
  id: string;
  accountLabel: string;
  peer: string;
  direction: Direction;
  phase: CallPhase;
  mode: CallMode;
  remoteHeld: boolean;
  video: boolean;
  /** The phone's id of this call (what a native video view is given); absent for a call nobody made (the preview calls). */
  callId?: string;
  /** Seconds since it was answered; absent while it rings. */
  elapsedSeconds?: number;
  actions: CallAction[];
}

export type CallStatus =
  | { kind: 'idle' }
  | { kind: 'dialing'; target: string }
  | { kind: 'ringingOut' }
  | { kind: 'incoming'; from: string; video: boolean }
  | { kind: 'active'; video: boolean; held: boolean; remoteHeld: boolean };

export interface CallView {
  status: CallStatus;
  /** The focus call's far end (raw), for the stage's name and avatar. */
  peer?: string;
  /** Seconds the focus call has run, for the header clock. */
  elapsedSeconds?: number;
  rows: CallRowView[];
  focusId?: string;
  canMerge: boolean;
  /** Two or more active video calls draw as tiles; one entry per call, with whether its picture has arrived. */
  tiles: { id: string; hasPicture: boolean }[];
  muted: boolean;
  cameraEnabled: boolean;
  /** The call sends the test pattern (self view shows a placeholder). */
  syntheticCall: boolean;
  hasRemotePicture: boolean;
  /** Loudness of the far end, 0 to 1; draws a halo. */
  remoteLevel: number;
  /** The Core's report line of the last answered call. */
  lastReport?: string;
}

/** One sample of the rates the inspector charts (Swift StatsRates). */
export interface RatePoint {
  second: number;
  videoKbitOut: number;
  fpsIn: number;
  fpsOut: number;
  audioPacketsIn: number;
  lossPercent: number;
}

export interface CallCounters {
  audioRtpSent: number;
  audioRtpReceived: number;
  audioRtpLost: number;
  videoRtpSent: number;
  videoRtpReceived: number;
  videoFramesEncoded: number;
  videoFramesDecoded: number;
  videoKeyframesSent: number;
  videoPliSent: number;
  videoPliReceived: number;
  videoBytesSent: number;
}

/** The running call in numbers; absent when no call is active (the inspector then shows the media card). */
export interface StatsView {
  rates: RatePoint[];
  /** Lost audio packets as a share of all due; absent before the first sample. */
  totalLossPercent?: number;
  counters?: CallCounters;
}

export type LogKind = 'info' | 'registration' | 'call' | 'hold' | 'warning' | 'error';

export interface LogEntryView {
  id: number;
  time: string;
  kind: LogKind;
  text: string;
}

export interface ToastView {
  key: L10nKey;
  args: string[];
  symbol: IconName;
}

/**
 * What the views' buttons do, as one object passed with the state. The model implements it (src/model/phoneModel.ts); a call
 * is named by the id of its row (the `user@domain` of its account), a past call by the id of its `RecentView`.
 */
export interface Actions {
  /** The number line of the dialer. */
  setTarget(text: string): void;
  /** A key of the keypad: a tone while a call is active, else a digit on the number line. */
  typeKey(key: string): void;
  /** The delete key of the number line. */
  backspace(): void;
  /** The Video (true) or Audio (false) button. */
  call(video: boolean): void;
  /** The "Call from" choice: an account id (`AccountView.id`). */
  setDialFrom(accountId: string): void;
  /** The source switch: the test pattern and tone (true) or the camera and microphone (false). */
  setSyntheticSource(on: boolean): void;
  answer(callId: string, video: boolean): void;
  decline(callId: string): void;
  /** End or Cancel; no id means the call the stage shows. */
  hangUp(callId?: string): void;
  hold(callId: string): void;
  resume(callId: string): void;
  /** Holds the call the stage shows, or gives a held one the focus back. */
  toggleHold(): void;
  merge(): void;
  split(callId: string): void;
  toggleMute(): void;
  toggleCamera(): void;
  /** Calls the far end of an earlier call again. */
  redial(recordId: number): void;
  toggleSidebar(): void;
  toggleInspector(): void;
  /** The trash button of the events log. */
  clearLog(): void;
  /** Unregister in the account menu: every account goes offline (one with a call stays). */
  unregister(): void;
  /** Edits the sign-in form's fields (Swift SignInCard's bindings). */
  setSignIn(fields: SignInFields): void;
  /** The sign-in form's Register button: saves the form's account and registers it. */
  register(): void;
  /** The sign-in form's profile picker: fills the form from a saved profile. */
  selectSignInProfile(profileId: string): void;
  /** "Connecting… Cancel": stops the registrations under way. */
  cancelRegister(): void;
  /** The "..." button of the account card. */
  openAccountEditor(): void;
  closeAccountEditor(): void;
  /** The register switch of a saved profile. */
  setRegister(profileId: string, on: boolean): void;
  saveProfile(draft: AccountDraft): Promise<SaveResult>;
  deleteProfile(profileId: string): Promise<void>;
  /** The saved password of a profile; empty when there is none. */
  loadPassword(profileId: string): Promise<string>;
}

/** Swift `isCallIdle`: no account has a call. */
export const isCallIdle = (call: CallView): boolean => call.rows.length === 0;

/** Swift `isCallActive`: the call the stage shows is answered (the status of a preview call, which has no phone, says idle). */
export const isCallActive = (call: CallView): boolean => call.rows.find((r) => r.id === call.focusId)?.phase === 'active';

const nothing = () => undefined;

/** Buttons that do nothing: a view shown on its own has no model behind it. */
export const noActions: Actions = {
  setTarget: nothing, typeKey: nothing, backspace: nothing, call: nothing, setDialFrom: nothing, setSyntheticSource: nothing,
  answer: nothing, decline: nothing, hangUp: nothing, hold: nothing, resume: nothing, toggleHold: nothing, merge: nothing,
  split: nothing, toggleMute: nothing, toggleCamera: nothing, redial: nothing, toggleSidebar: nothing, toggleInspector: nothing, clearLog: nothing, unregister: nothing, setSignIn: nothing, register: nothing, selectSignInProfile: nothing, cancelRegister: nothing, openAccountEditor: nothing, closeAccountEditor: nothing,
  setRegister: nothing, saveProfile: async () => ({ ok: false, error: { kind: 'storage' } }), deleteProfile: async () => undefined,
  loadPassword: async () => '',
};

export interface ViewState {
  window: {
    showSidebar: boolean;
    showInspector: boolean;
  };
  /** The registration of the focus or dialling account: the badge by the brand mark. */
  registration: RegistrationState;
  isRegistered: boolean;
  accounts: AccountView[];
  signIn: SignInView;
  dialer: DialerView;
  recents: { records: RecentView[]; missedCount: number };
  call: CallView;
  stats?: StatsView;
  log: LogEntryView[];
  toast?: ToastView;
  /** Present while the account editor sheet is open. */
  accountEditor?: AccountEditorView;
}
