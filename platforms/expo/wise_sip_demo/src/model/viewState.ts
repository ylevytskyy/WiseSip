import { profileDisplayName } from '../kit/accountProfile';
import type { AccountEditorView, AccountView, StatsView, ViewState } from '../view/state';
import { PhoneModel } from './phoneModel';

/** Whole seconds since `since` on the model's clock; undefined while there is no such moment. */
function elapsed(model: PhoneModel, since: Date | null | undefined): number | undefined {
  return since ? Math.max(0, Math.floor((model.clock.now() - since.getTime()) / 1000)) : undefined;
}

/** The running call in numbers; absent when no call is active or the first poll has not come. */
function statsView(model: PhoneModel): StatsView | undefined {
  const s = model.stats;
  if (model.status.call.kind !== 'active' || !s) return undefined;
  const loss = model.statsHistory.totalLossPercent;
  return {
    rates: model.statsHistory.rates.map((r) => ({ ...r })),
    ...(loss !== null ? { totalLossPercent: loss } : {}),
    counters: {
      audioRtpSent: s.audioRtpSent, audioRtpReceived: s.audioRtpReceived, audioRtpLost: s.audioRtpLost, videoRtpSent: s.videoRtpSent,
      videoRtpReceived: s.videoRtpReceived, videoFramesEncoded: s.videoFramesEncoded, videoFramesDecoded: s.videoFramesDecoded,
      videoKeyframesSent: s.videoKeyframesSent, videoPliSent: s.videoPliSent, videoPliReceived: s.videoPliReceived,
      videoBytesSent: s.videoBytesSent,
    },
  };
}

/** The sheet of the account editor: every saved profile with its switch and what its account is doing. */
function accountEditorView(model: PhoneModel): AccountEditorView {
  return {
    ephemeral: model.isEphemeralCLISession,
    profiles: model.accountStore.profiles.map((p) => ({
      id: p.id,
      label: profileDisplayName(p),
      subtitle: `${p.user}@${p.domain}:${p.port} · ${p.transport === 'tcp' ? 'TCP' : 'UDP'}`,
      on: model.accountStore.isSwitchedOn(p.id),
      registration: { ...model.registration(p.id) },
      busy: model.sessions.some((s) => s.profileId === p.id && s.hasCall),
      canModify: model.canModifyProfile(p.id),
      profile: p,
    })),
  };
}

/** The sign-in form's profile picker (Swift SignInCard: hidden in a command-line session) and its "none switched on" note. */
function signInProfiles(model: PhoneModel): Pick<ViewState['signIn'], 'profiles' | 'selectedProfileId' | 'noneOn'> {
  const profiles = model.isEphemeralCLISession ? [] : model.accountStore.profiles;
  const selected = profiles.find((p) => p.user === model.user && p.domain === model.server);
  return {
    profiles: profiles.map((p) => ({ id: p.id, label: profileDisplayName(p) })),
    ...(selected ? { selectedProfileId: selected.id } : {}),
    noneOn: model.accountStore.profiles.length > 0 && model.sessions.length === 0,
  };
}

/** What the views read, as one plain value (ViewState, src/view/state.ts) read off the model. */
/** The phone's id of the call of this account on the board; none for a preview call, which has no phone. */
const callIdOf = (model: PhoneModel, key: string): string | undefined => model.sessions.find((s) => s.key === key)?.currentCall?.id;

export function toViewState(model: PhoneModel): ViewState {
  const status = model.status;
  const dial = model.dialSession;
  const listed = model.listedSessions;
  const accounts: AccountView[] = listed.map((s) => ({
    id: s.key,
    label: s.label,
    user: s.account.user,
    domain: s.account.domain,
    port: s.account.port,
    transport: s.account.transport === 'tcp' ? 'TCP' : 'UDP',
    subtitle: `${s.account.user} · ${s.account.transport === 'tcp' ? 'TCP' : 'UDP'}`,
    registration: { ...s.status.registration },
    ...(s.registeredAt ? { registeredAt: PhoneModel.time(s.registeredAt) } : {}),
  }));
  const current = model.focusSession?.history.current;
  const stats = statsView(model);
  const fromKey = dial && listed.some((s) => s.key === dial.key) ? dial.key : listed[0]?.key;
  return {
    window: { showSidebar: model.showSidebar, showInspector: model.showInspector },
    registration: { ...status.registration },
    isRegistered: model.isRegistered,
    accounts,
    signIn: {
      user: model.user, password: model.password, server: model.server, portText: model.portText, tcp: model.tcp,
      busy: model.isRegistering, canRegister: model.canRegister && !model.isRegistering,
      ...signInProfiles(model),
      ...(status.registration.kind === 'failed' ? { failure: status.registration.reason } : {}),
    },
    dialer: {
      target: model.dialTarget, sentDigits: model.sentDigits, ...(fromKey ? { fromAccountId: fromKey } : {}), canCall: model.canCall(),
      syntheticSource: model.useSyntheticSource, canChangeSource: model.canChangeSource,
    },
    recents: {
      records: model.allCalls.records.map((r) => ({
        id: r.id, peer: r.peer, direction: r.direction, video: r.video, time: PhoneModel.time(r.startedAt),
        outcome:
          r.outcome.kind === 'answered' ? { kind: 'answered', seconds: Math.floor(r.outcome.duration) }
          : r.outcome.kind === 'failed' ? { kind: 'failed', why: r.outcome.reason }
          : { kind: r.outcome.kind },
      })),
      missedCount: model.allCalls.missedCount,
    },
    call: {
      status: { ...status.call },
      ...(current ? { peer: current.peer } : {}),
      ...(elapsed(model, current?.answeredAt) !== undefined ? { elapsedSeconds: elapsed(model, current?.answeredAt) } : {}),
      rows: model.board.rows.map((row) => ({
        id: row.id, accountLabel: row.accountLabel, peer: row.peer, direction: row.direction, phase: row.phase, mode: row.mode,
        remoteHeld: row.remoteHeld, video: row.video,
        ...(callIdOf(model, row.id) ? { callId: callIdOf(model, row.id) } : {}),
        ...(elapsed(model, row.answeredAt) !== undefined ? { elapsedSeconds: elapsed(model, row.answeredAt) } : {}),
        actions: model.board.actions(row.id),
      })),
      ...(model.board.focus ? { focusId: model.board.focus.id } : {}),
      canMerge: model.board.canMerge,
      tiles: model.tileRows.map((r) => ({ id: r.id, hasPicture: model.pictures.has(r.id) })),
      muted: model.isMuted,
      cameraEnabled: model.isCameraEnabled,
      syntheticCall: model.callIsSynthetic,
      hasRemotePicture: model.focusSession ? model.pictures.has(model.focusSession.key) : false,
      remoteLevel: model.remoteLevel,
      ...(model.lastReport !== null ? { lastReport: model.lastReport } : {}),
    },
    ...(stats ? { stats } : {}),
    ...(model.toast ? { toast: { key: model.toast.key, args: [...model.toast.args], symbol: model.toast.symbol } } : {}),
    ...(model.showAccountEditor ? { accountEditor: accountEditorView(model) } : {}),
    log: model.logEntries.map((e) => ({ id: e.id, time: PhoneModel.time(e.date), kind: e.kind, text: e.text })),
  };
}
