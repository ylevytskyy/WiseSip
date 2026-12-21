// A call on the screen (Swift WiseSipUI `CallView`, which the Swift Messenger's `CallScreen` shows): the remote picture
// or the far end's name, this side's picture in a corner, the state as text and the controls of the softphone (mute,
// camera, hold, keypad, end). The same view stays through the call's end, without its controls; `EndedCall` adds Close.
import Ionicons from '@expo/vector-icons/Ionicons';
import { useEffect, useState } from 'react';
import { Pressable, StyleSheet, Text, View, type ViewStyle } from 'react-native';
import type { CallInfo } from 'wisesip-expo/src/types';

import type { CallHandleID } from '../../kit/appEvent';
import { useModel } from '../modelContext';
import { callClock, callText, type CallTextKey, endText } from './callTexts';
import { videoViews } from './videoViews';

// Swift `Backdrop`: dark, with two soft lights (purple top left, cyan bottom right).
const BACKDROP = {
  backgroundImage:
    'radial-gradient(circle at 0% 0%, rgba(175,82,222,0.35), rgba(0,0,0,0) 500px), ' +
    'radial-gradient(circle at 100% 100%, rgba(50,173,230,0.22), rgba(0,0,0,0) 500px), ' +
    'linear-gradient(180deg, rgb(18,18,36), rgb(5,8,18))',
} as unknown as ViewStyle;

export function Backdrop() {
  return <View style={[StyleSheet.absoluteFill, styles.backdropBase, BACKDROP]} pointerEvents="none" />;
}

const AVATAR = { backgroundImage: 'linear-gradient(135deg, #AF52DE, #32ADE6)' } as unknown as ViewStyle;

/** The first letter of a name on a coloured disc (Swift `Avatar`). */
export function Avatar({ name, size }: { name: string; size: number }) {
  return (
    <View style={[{ width: size, height: size, borderRadius: size / 2 }, styles.avatar, AVATAR]} accessibilityElementsHidden>
      <Text style={[styles.avatarLetter, { fontSize: size * 0.45 }]}>{(name[0] ?? '?').toUpperCase()}</Text>
    </View>
  );
}

/** How a call screen names the far end: the app's name for the person, else the peer (the user part of the address). */
export function useCallTitle(id: CallHandleID): string {
  const model = useModel();
  const name = model.callCenter.contactName(id)?.trim() ?? '';
  return name !== '' ? name : (model.calls.details(id)?.peer ?? '');
}

/** One line for a refused command (Swift `PhoneError.line`). */
export function errorLine(error: unknown): string {
  const code = typeof error === 'object' && error !== null ? (error as { error?: unknown }).error : undefined;
  const keys: Record<string, CallTextKey> = {
    wrongState: 'call.error.wrong_state',
    noSuchCall: 'call.error.no_such_call',
    stopped: 'call.error.stopped',
    notRegistered: 'call.error.not_registered',
    busy: 'call.error.busy',
  };
  if (typeof code === 'string' && Object.hasOwn(keys, code)) return callText(keys[code]);
  return callText('call.error.refused', typeof code === 'string' ? code : String(error));
}

/** A round button with its label under it (Swift `CallControls.button`, the incoming call's buttons and Close). */
export function RoundButton(props: {
  icon: keyof typeof Ionicons.glyphMap;
  label: string;
  onPress: () => void;
  fill?: string;
  isOn?: boolean;
  size?: number;
  /** The receiver laid down (SF Symbols' `phone.down`): Ionicons has the receiver only upright. */
  down?: boolean;
  testID: string;
}) {
  const size = props.size ?? 48;
  const background = props.fill ?? (props.isOn ? '#FFFFFF' : 'rgba(255,255,255,0.18)');
  return (
    <Pressable onPress={props.onPress} accessibilityRole="button" accessibilityLabel={props.label} testID={props.testID} style={styles.roundButton}>
      <View style={[styles.roundCircle, { width: size, height: size, borderRadius: size / 2, backgroundColor: background }]}>
        <Ionicons
          name={props.icon}
          size={size * 0.4}
          color={props.isOn && !props.fill ? '#000000' : '#FFFFFF'}
          style={props.down ? styles.down : undefined}
        />
      </View>
      <Text style={[styles.roundLabel, { fontSize: size > 50 ? 12 : 11 }]} numberOfLines={1}>
        {props.label}
      </Text>
    </Pressable>
  );
}

const KEYS = [['1', '2', '3'], ['4', '5', '6'], ['7', '8', '9'], ['*', '0', '#']];

/** Seconds since the call was first seen active (the SDK's call carries no start), ticking once a second. */
function useActiveSeconds(call: CallInfo | null): number {
  const active = call?.state === 'active';
  const [seconds, setSeconds] = useState(0);
  useEffect(() => {
    if (!active) return;
    const since = Date.now();
    const timer = setInterval(() => setSeconds((Date.now() - since) / 1000), 1000);
    return () => clearInterval(timer);
  }, [active]);
  return seconds;
}

function statusText(call: CallInfo, seconds: number): string {
  switch (call.state) {
    case 'calling':
      return callText('call.status.calling');
    case 'ringing':
      return callText('call.status.ringing');
    case 'incoming':
      return callText('call.status.incoming');
    case 'active':
      if (call.isOnHold) return callText('call.status.on_hold');
      if (call.isRemoteOnHold) return callText('call.status.held_remote');
      return callClock(seconds);
    case 'ended':
      return call.end ? endText(call.end) : callText('call.end.unknown');
  }
}

/** The picture of a side: the native view, or on the web a placeholder tile. */
function Picture({ kind, callId }: { kind: 'remote' | 'preview'; callId: string }) {
  const views = videoViews();
  if (views) {
    // The far end's picture all in view, with bars (Swift WiseSipUI's VideoView is aspect fit), so the name above it shows.
    return kind === 'remote' ? <views.Remote callId={callId} scaling="fit" style={StyleSheet.absoluteFill} /> : <views.Preview style={StyleSheet.absoluteFill} />;
  }
  return (
    <View style={[StyleSheet.absoluteFill, styles.placeholder]} testID={kind === 'remote' ? 'call-remote-video' : 'call-preview'}>
      <Ionicons name={kind === 'remote' ? 'videocam' : 'person'} size={kind === 'remote' ? 40 : 22} color="rgba(255,255,255,0.6)" />
      {kind === 'preview' ? <Text style={styles.placeholderText}>{callText('preview.camera')}</Text> : null}
    </View>
  );
}

export default function CallScreen({ id }: { id: CallHandleID }) {
  const model = useModel();
  const call = model.calls.call(id);
  const title = useCallTitle(id);
  const seconds = useActiveSeconds(call);
  const [muted, setMuted] = useState(false);
  const [camera, setCamera] = useState(true);
  const [keypad, setKeypad] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (!call) return null;

  const phone = model.backend.phone;
  const ended = call.state === 'ended';
  const videoActive = call.hasVideo && call.state === 'active';
  const showsRemote = videoActive && !call.isRemoteOnHold;
  const showsAvatar = !(videoActive && !call.isOnHold && !call.isRemoteOnHold);

  const run = (command: () => Promise<void>) => {
    command().then(() => setError(null), (e: unknown) => setError(errorLine(e)));
  };

  return (
    <View style={styles.fill} testID="call-screen">
      <Backdrop />
      {showsRemote ? <Picture kind="remote" callId={call.id} /> : null}
      <View style={[styles.header, videoActive ? styles.headerTop : styles.headerCentre]}>
        {showsAvatar ? <Avatar name={title} size={112} /> : null}
        <Text style={styles.title} numberOfLines={1} testID="call-title">
          {title}
        </Text>
        <Text style={styles.status} testID="call-status">
          {statusText(call, seconds)}
        </Text>
      </View>
      <View style={styles.bottom}>
        {call.hasVideo && !ended ? (
          <View style={styles.previewRow}>
            <View style={styles.preview}>
              <Picture kind="preview" callId={call.id} />
            </View>
          </View>
        ) : null}
        {error ? (
          <Text style={styles.error} numberOfLines={1} testID="call-error">
            {error}
          </Text>
        ) : null}
        {keypad && !ended ? (
          <View style={styles.keypad} testID="call-keypad">
            {KEYS.map((row) => (
              <View key={row.join('')} style={styles.keyRow}>
                {row.map((key) => (
                  <Pressable
                    key={key}
                    style={styles.key}
                    onPress={() => run(() => phone.sendDtmf(call.id, key))}
                    accessibilityRole="button"
                    accessibilityLabel={callText('call.key', key)}
                    testID={`call-key-${key}`}
                  >
                    <Text style={styles.keyText}>{key}</Text>
                  </Pressable>
                ))}
              </View>
            ))}
          </View>
        ) : null}
        {!ended ? (
          <View style={styles.controls} testID="call-controls">
            <RoundButton
              icon={muted ? 'mic-off' : 'mic'}
              label={callText(muted ? 'call.unmute' : 'call.mute')}
              isOn={muted}
              onPress={() => run(async () => {
                await phone.setMuted(call.account, !muted);
                setMuted(!muted);
              })}
              testID="call-mute"
            />
            {call.hasVideo ? (
              <RoundButton
                icon={camera ? 'videocam' : 'videocam-off'}
                label={callText(camera ? 'call.stop_video' : 'call.start_video')}
                isOn={!camera}
                onPress={() => run(async () => {
                  await phone.setCameraEnabled(call.account, !camera);
                  setCamera(!camera);
                })}
                testID="call-camera"
              />
            ) : null}
            <RoundButton
              icon={call.isOnHold ? 'play' : 'pause'}
              label={callText(call.isOnHold ? 'call.resume' : 'call.hold')}
              isOn={call.isOnHold}
              onPress={() => run(() => (call.isOnHold ? phone.resume(call.id) : phone.hold(call.id)))}
              testID="call-hold"
            />
            <RoundButton icon="keypad" label={callText('call.keypad')} isOn={keypad} onPress={() => setKeypad((open) => !open)} testID="call-keypad-button" />
            <RoundButton icon="call" label={callText('call.end')} fill="#FF3B30" down onPress={() => run(() => model.callCenter.hangUp(id))} testID="call-end" />
          </View>
        ) : (
          <View style={styles.endedSpace} />
        )}
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1, overflow: 'hidden', backgroundColor: '#000000' },
  backdropBase: { backgroundColor: 'rgb(10,10,22)' },
  avatar: { alignItems: 'center', justifyContent: 'center', backgroundColor: '#8E6FE0' },
  avatarLetter: { color: '#FFFFFF', fontWeight: '700' },
  header: { position: 'absolute', left: 0, right: 0, alignItems: 'center', gap: 8, paddingHorizontal: 20 },
  headerTop: { top: 18 },
  headerCentre: { top: 0, bottom: 0, justifyContent: 'center' },
  title: { color: '#FFFFFF', fontSize: 28, fontWeight: '700' },
  status: {
    color: 'rgba(255,255,255,0.85)', fontSize: 16, fontWeight: '500', paddingHorizontal: 12, paddingVertical: 4,
    backgroundColor: 'rgba(0,0,0,0.35)', borderRadius: 999, overflow: 'hidden', fontVariant: ['tabular-nums'],
  },
  bottom: { position: 'absolute', left: 0, right: 0, bottom: 0, alignItems: 'center', gap: 8 },
  previewRow: { alignSelf: 'stretch', flexDirection: 'row', justifyContent: 'flex-end', paddingHorizontal: 20 },
  preview: {
    width: 160, height: 120, borderRadius: 12, overflow: 'hidden', borderWidth: 1, borderColor: 'rgba(255,255,255,0.4)',
    backgroundColor: '#000000',
  },
  placeholder: { alignItems: 'center', justifyContent: 'center', gap: 6, backgroundColor: 'rgb(26,26,26)' },
  placeholderText: { color: 'rgba(255,255,255,0.6)', fontSize: 11, fontWeight: '500' },
  error: { color: '#FFD60A', fontSize: 13, fontWeight: '500' },
  keypad: { padding: 14, gap: 8, borderRadius: 18, backgroundColor: 'rgba(0,0,0,0.6)' },
  keyRow: { flexDirection: 'row', gap: 8 },
  key: { width: 48, height: 40, alignItems: 'center', justifyContent: 'center' },
  keyText: { color: '#FFFFFF', fontSize: 20, fontWeight: '500' },
  controls: {
    flexDirection: 'row', alignItems: 'flex-start', gap: 14, paddingHorizontal: 18, paddingVertical: 12, marginTop: 8,
    marginBottom: 20, borderRadius: 24, backgroundColor: 'rgba(0,0,0,0.45)',
  },
  roundButton: { alignItems: 'center', gap: 5 },
  roundCircle: { alignItems: 'center', justifyContent: 'center' },
  down: { transform: [{ rotate: '135deg' }] },
  roundLabel: { color: '#FFFFFF', fontWeight: '500' },
  endedSpace: { height: 20 },
});
