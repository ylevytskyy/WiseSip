import { useState } from 'react';
import * as Clipboard from 'expo-clipboard';
import { ScrollView, View } from 'react-native';
import { Avatar, AppText, Chip, PressableScale, PrimaryButton, PulseRings, BrandMark } from '../../design/components';
import { Icon, type IconName } from '../../design/icons';
import { withOpacity } from '../../design/palette';
import { useTheme } from '../../design/theme';
import { radius, spacing, typography } from '../../design/tokens';
import { t } from '../../l10n/strings';
import { Peer } from '../../model/peer';
import type { RecentView, ViewState } from '../state';
import { formatClock } from './clock';
import { useNarrow } from '../layout/NarrowShell';
import { StageGlass as Glass, useFlat } from './surface';

/** How tall the centre can afford its hero to be: full avatar, a small one, or text only. */
export type HeroSize = 'full' | 'compact' | 'text';

/** The hero for a centre height: 380+ draws the big avatar, 200+ a small one, under that only the lines. */
export const heroSize = (availableHeight: number): HeroSize => (availableHeight >= 380 ? 'full' : availableHeight >= 200 ? 'compact' : 'text');

/** The far end as a face: while it rings, in an audio call, and until its first picture (Swift PeerHero). */
export function PeerHero({ peer, ringing, level, caption, size = 'full' }: { peer: Peer; ringing: boolean; level: number; caption: string; size?: HeroSize }) {
  const theme = useTheme();
  const avatar = size === 'full' ? 112 : 64;
  return (
    <View style={{ alignItems: 'center', gap: 14 }}>
      {size !== 'text' ? (
        <View style={{ width: size === 'full' ? 220 : 96, height: size === 'full' ? 220 : 96, alignItems: 'center', justifyContent: 'center' }}>
          {ringing ? <PulseRings color={theme.cyan} size={avatar} /> : null}
          <View
            style={{
              position: 'absolute', width: avatar, height: avatar, borderRadius: avatar / 2, backgroundColor: withOpacity(theme.green, 0.35),
              transform: [{ scale: 1 + Math.min(1, level * 2.2) * 0.38 }], opacity: level > 0 ? 1 : 0,
            }}
          />
          <Avatar peer={peer} size={avatar} />
        </View>
      ) : null}
      <AppText size={size === 'full' ? 28 : 22} weight="bold" rounded lines={1}>{peer.name}</AppText>
      {peer.address !== peer.name ? <AppText size={13} tone="secondary" lines={1}>{peer.address}</AppText> : null}
      <AppText size={14} weight="medium" tone="secondary">{caption}</AppText>
    </View>
  );
}

/**
 * The call is on hold, here (local) or at the far end (Swift HoldNotice).
 */
export function HoldNotice({ local }: { local: boolean }) {
  const theme = useTheme();
  // Capture effect: vibrancy labels draw as plain black in cacheDisplay (reference/hold.png shows only the amber disc).
  const ink = useFlat() ? 'black' : undefined;
  return (
    <Glass radius={22} style={{ alignItems: 'center', gap: 10, paddingHorizontal: 28, paddingVertical: 22 }}>
      <Icon name="pause.circle.fill" size={52} color={theme.amber} />
      <AppText size={22} weight="bold" rounded color={ink}>{t(local ? 'stageHoldLocalTitle' : 'stageHoldRemoteTitle')}</AppText>
      <AppText size={13} tone="secondary" color={ink}>{t(local ? 'stageHoldLocalSubtitle' : 'stageHoldRemoteSubtitle')}</AppText>
    </Glass>
  );
}

/** A bordered small button with a symbol (Swift .bordered, .controlSize(.small)). */
function SmallButton({ title, symbol, onPress }: { title: string; symbol: IconName; onPress: () => void }) {
  const theme = useTheme();
  return (
    <PressableScale
      label={title}
      onPress={onPress}
      style={{ flexDirection: 'row', alignItems: 'center', gap: 4, height: 24, paddingHorizontal: spacing.sm, borderRadius: radius.sm, backgroundColor: theme.controlFill, borderWidth: 1, borderColor: theme.hairline }}
    >
      <Icon name={symbol} size={11} color={theme.primary} />
      <AppText size={11} weight="medium">{title}</AppText>
    </PressableScale>
  );
}

/** The Core's report line ("ENDED reason=local-bye duration=2.0 …") as its key=value pairs, underscores read as spaces (Swift ReportView.fields). */
function reportFields(line: string): [string, string][] {
  return line.split(' ').flatMap((part) => {
    const at = part.indexOf('=');
    return at > 0 && at < part.length - 1 ? [[part.slice(0, at).replace(/_/g, ' '), part.slice(at + 1)] as [string, string]] : [];
  });
}

/** Every counter the Core kept of the last call, in two columns, and Copy for the whole line (Swift ReportView). */
function CallReport({ line }: { line: string }) {
  return (
    <Glass testID="call-report" radius={16} style={{ width: '100%', maxWidth: 520, maxHeight: 360, padding: spacing.lg, gap: 10 }}>
      <View style={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' }}>
        <AppText {...typography.headline}>{t('stageReportTitle')}</AppText>
        <SmallButton title={t('stageReportCopy')} symbol="doc.on.doc" onPress={() => void Clipboard.setStringAsync(line).catch(() => undefined)} />
      </View>
      <ScrollView contentContainerStyle={{ flexDirection: 'row', flexWrap: 'wrap', rowGap: 5, columnGap: 18 }}>
        {reportFields(line).map(([key, value]) => (
          <View key={key} style={{ flexBasis: '45%', flexGrow: 1, flexDirection: 'row', justifyContent: 'space-between', gap: spacing.xs }}>
            <AppText size={11} tone="secondary" lines={1} style={{ flexShrink: 1 }}>{key}</AppText>
            <AppText size={11} weight="medium" digits>{value}</AppText>
          </View>
        ))}
      </ScrollView>
    </Glass>
  );
}

/** How the last call went: who, the outcome and a line under it, and the Report button of an answered call (Swift LastCallCard). */
export function LastCallCard({ record, onReport }: { record: RecentView; onReport?: () => void }) {
  const theme = useTheme();
  const peer = new Peer(record.peer);
  const o = record.outcome;
  const [title, line, tint] =
    o.kind === 'answered' ? [t('stageLastCallEnded'), t('stageLastCallLasted', formatClock(o.seconds)), undefined]
    : o.kind === 'missed' ? [t('stageLastCallMissed'), t('stageLastCallMissedSubtitle'), theme.red]
    : o.kind === 'declined' ? [t('stageLastCallDeclined'), t('stageLastCallDeclinedSubtitle'), theme.amber]
    : o.kind === 'cancelled' ? [t('stageLastCallCancelled'), t('stageLastCallCancelledSubtitle'), undefined]
    : [t('stageLastCallFailed'), o.why, theme.amber];
  return (
    <Glass testID="last-call" radius={16} style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.md, padding: spacing.md, width: '100%', maxWidth: 420, marginTop: 14 }}>
      <Avatar peer={peer} size={40} />
      <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
        <View style={{ flexDirection: 'row', alignItems: 'center', gap: spacing.xs }}>
          <AppText size={13} weight="semibold" color={tint}>{title}</AppText>
          <AppText size={13} tone="tertiary">·</AppText>
          <AppText size={13} weight="medium" lines={1} style={{ flexShrink: 1 }}>{peer.name}</AppText>
        </View>
        <AppText {...typography.caption} tone="secondary" lines={2}>{line}</AppText>
      </View>
      {onReport ? (
        <SmallButton title={t('stageReportButton')} symbol="list.bullet.rectangle" onPress={onReport} />
      ) : null}
    </Glass>
  );
}

/** The last call's card and, while its Report button is on, its report; keyed by the call, so a new call starts closed. */
function LastCall({ record, report }: { record: RecentView; report?: string }) {
  const [showReport, setShowReport] = useState(false);
  // Swift reportIsOfLastCall: the report is of the last call only when that call was answered.
  const line = record.outcome.kind === 'answered' ? report : undefined;
  return (
    <>
      <LastCallCard record={record} onReport={line ? () => setShowReport((open) => !open) : undefined} />
      {showReport && line ? <CallReport line={line} /> : null}
    </>
  );
}

/** No call: what the phone can do, and how the last call went (Swift IdleHero). */
export function IdleHero({ registered, last, report, onSignIn }: { registered: boolean; last?: RecentView; report?: string; onSignIn?: () => void }) {
  const theme = useTheme();
  const narrow = useNarrow();
  return (
    <View style={{ alignItems: 'center', alignSelf: narrow ? 'stretch' : undefined, gap: 14, maxWidth: 520 }}>
      <BrandMark size={72} />
      <AppText size={26} weight="bold" rounded align="center">{t(registered ? 'stageIdleReadyTitle' : 'stageIdleUnregisteredTitle')}</AppText>
      <AppText size={14} tone="secondary" align="center">{t(registered ? 'stageIdleReadySubtitle' : 'stageIdleUnregisteredSubtitle')}</AppText>
      {/* An empty phone has nowhere obvious to start: on the narrow layout a button opens the sidebar's sign-in card. */}
      {!registered && onSignIn ? <PrimaryButton title={t('stageIdleSignInButton')} onPress={onSignIn} /> : null}
      <View testID="idle-chips" style={{ flexDirection: 'row', flexWrap: 'wrap', justifyContent: 'center', gap: spacing.xs, marginTop: 2 }}>
        <Chip text={t('stageChipH264Video')} symbol="video.fill" tint={theme.cyan} />
        <Chip text={t('stageChipG711Audio')} symbol="waveform" tint={theme.violet} />
        <Chip text={t('stageChipHold')} symbol="pause.fill" />
        <Chip text={t('stageChipDtmf')} symbol="circle.grid.3x3.fill" />
        <Chip text={t('stageChipTransport')} symbol="network" />
      </View>
      {last ? <LastCall key={last.id} record={last} report={report} /> : null}
    </View>
  );
}

/** What the middle of the stage shows for the focus call (Swift StageView.centre). */
export function StageCentre({ state, hero = 'full', onSignIn }: { state: ViewState; hero?: HeroSize; onSignIn?: () => void }) {
  const { call } = state;
  const status = call.status;
  const peer = new Peer(call.peer ?? '?');
  switch (status.kind) {
    case 'idle':
      return <IdleHero registered={state.isRegistered} last={state.recents.records[0]} report={call.lastReport} onSignIn={onSignIn} />;
    case 'dialing':
    case 'ringingOut':
      return <PeerHero peer={peer} ringing level={0} size={hero} caption={t(status.kind === 'ringingOut' ? 'stageRinging' : 'stageCalling')} />;
    case 'incoming':
      return null;
    case 'active':
      if (status.held || status.remoteHeld) return <HoldNotice local={status.held} />;
      if (!status.video) return <PeerHero peer={peer} ringing={false} level={call.remoteLevel} size={hero} caption={t('stageAudioCall')} />;
      if (!call.hasRemotePicture) return <PeerHero peer={peer} ringing={false} level={0} size={hero} caption={t('stageWaitingForVideo')} />;
      return null;
  }
}
