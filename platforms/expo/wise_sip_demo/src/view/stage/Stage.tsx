import { useState } from 'react';
import { View } from 'react-native';
import { useTheme } from '../../design/theme';
import { spacing } from '../../design/tokens';
import { useNarrow } from '../layout/NarrowShell';
import { isCallActive, isCallIdle, type Actions, type ViewState } from '../state';
import { heroSize, StageCentre } from './AudioCallView';
import { Backdrop } from './Backdrop';
import { CallList } from './CallList';
import { CallTiles } from './CallTiles';
import { ControlBar } from './ControlBar';
import { LocalPreview } from './LocalPreview';
import { StageToast } from './StageToast';
import { TopBar } from './TopBar';
import { useInsets, type Insets } from '../layout/insets';
import { useVideoViews } from './videoViews';

const fill = { position: 'absolute', left: 0, top: 0, right: 0, bottom: 0 } as const;

/** Padding of an overlay layer: `base` on every side plus the safe area (and `extraTop` under the top buttons). */
const edges = (insets: Insets, base: number, extraTop = 0) => ({
  paddingTop: base + extraTop + insets.top,
  paddingRight: base + insets.right,
  paddingBottom: base + insets.bottom,
  paddingLeft: base + insets.left,
});

/** The call cards over the stage: only with two or more calls on a phone (one call's card repeats the pill and the hero). */
export const showsCallList = (narrow: boolean, rows: number): boolean => rows > 0 && (!narrow || rows >= 2);

/** The middle of the window: the far end's picture, or what the phone is doing instead (Swift StageView). */
export function Stage({ state, actions }: { state: ViewState; actions: Actions }) {
  const theme = useTheme();
  const insets = useInsets();
  const narrow = useNarrow();
  const views = useVideoViews();
  const [size, setSize] = useState({ width: 620, height: 760 });
  // On a phone the call list sits over the stage: the centre starts under it, and the hero shrinks to fit.
  const [listBottom, setListBottom] = useState(0);
  const [centreHeight, setCentreHeight] = useState(0);
  const { call } = state;
  const status = call.status;
  const isActive = isCallActive(call);
  const idle = isCallIdle(call);
  const activeVideo = status.kind === 'active' && status.video;
  const showsTiles = call.tiles.length >= 2;
  const showsVideo = activeVideo && call.hasRemotePicture && !showsTiles;
  const dimmed = showsVideo && status.kind === 'active' && (status.held || status.remoteHeld);
  const focusCallId = call.rows.find((r) => r.id === call.focusId)?.callId;
  const ringing = call.rows.some((r) => r.phase === 'incoming');
  const showList = showsCallList(narrow, call.rows.length);
  const topPad = narrow && showList ? listBottom + 8 : insets.top;
  const bottomPad = (idle ? 0 : 90) + insets.bottom;
  const hero = narrow ? heroSize(centreHeight - topPad - bottomPad) : 'full';
  return (
    <View
      testID="stage"
      style={{ flex: 1, overflow: 'hidden', backgroundColor: theme.stage }}
      onLayout={(e) => setSize({ width: e.nativeEvent.layout.width, height: e.nativeEvent.layout.height })}
    >
      <Backdrop width={size.width} height={size.height} />
      {/* The far end's picture: the native view on iOS; where there is none (the web) it is the black the pictures show. */}
      <View pointerEvents="none" style={[fill, { backgroundColor: 'black', opacity: showsVideo ? 1 : 0 }]}>
        {views && showsVideo && focusCallId ? <views.Remote callId={focusCallId} style={{ flex: 1 }} /> : null}
      </View>
      {dimmed ? <View pointerEvents="none" style={[fill, { backgroundColor: 'rgba(0,0,0,0.55)' }]} /> : null}

      {!showsTiles ? (
        <View
          pointerEvents="box-none"
          onLayout={(e) => setCentreHeight(e.nativeEvent.layout.height)}
          style={[fill, { alignItems: 'center', justifyContent: 'center', paddingTop: topPad, paddingLeft: spacing.xl + insets.left, paddingRight: spacing.xl + insets.right, paddingBottom: bottomPad }]}
        >
          <StageCentre state={state} hero={hero} onSignIn={narrow ? () => actions.toggleSidebar() : undefined} />
        </View>
      ) : null}

      {isActive && !showsTiles && activeVideo ? (
        <View pointerEvents="box-none" style={[fill, edges(insets, 14), { alignItems: 'flex-end', justifyContent: 'flex-end', paddingBottom: 14 + 104 + insets.bottom }]}>
          <LocalPreview call={call} />
        </View>
      ) : null}

      {showsTiles ? (
        <View pointerEvents="box-none" style={[fill, edges(insets, 14), { gap: spacing.md }]}>
          <View
            style={{ paddingTop: 52, alignItems: 'center' }}
            onLayout={(e) => setListBottom(e.nativeEvent.layout.y + e.nativeEvent.layout.height)}
          >
            <CallList state={state} actions={actions} />
          </View>
          <CallTiles state={state} />
          <View style={{ height: 92 }} />
        </View>
      ) : showList ? (
        <View testID="stage-calls" pointerEvents="box-none" style={[fill, edges(insets, 14, 52), { alignItems: 'center' }]}>
          <View style={narrow ? { alignSelf: 'stretch', alignItems: 'center' } : undefined} onLayout={(e) => setListBottom(e.nativeEvent.layout.y + e.nativeEvent.layout.height)}>
            <CallList state={state} actions={actions} />
          </View>
        </View>
      ) : null}

      <View testID="stage-controls" pointerEvents="box-none" style={[fill, edges(insets, 14), { gap: 10, justifyContent: 'flex-start' }]}>
        <TopBar state={state} showHeader={isActive && !showsTiles} actions={actions} />
        <StageToast toast={state.toast} />
        {/* Empty room over the stage centre: touches go through to what the centre shows (the last-call card's Report). */}
        <View pointerEvents="none" style={{ flex: 1 }} />
        {!idle && !ringing ? (
          <View style={{ alignItems: 'center' }}>
            <ControlBar call={call} sentDigits={state.dialer.sentDigits} actions={actions} />
          </View>
        ) : null}
      </View>
    </View>
  );
}
