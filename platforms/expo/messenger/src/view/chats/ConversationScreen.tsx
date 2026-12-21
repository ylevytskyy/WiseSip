// The conversation of one account with one peer (Swift ConversationView.swift). A chat that does not exist yet is made
// by the first send, so the screen works from the `ChatTarget` and reads the chat by account and peer.
import Ionicons from '@expo/vector-icons/Ionicons';
import { useEffect, useRef, useState } from 'react';
import { Pressable, ScrollView, type ScrollViewInstance, StyleSheet, Text, View } from 'react-native';

import type { ChatTarget } from '../../kit/chatList';
import {
  type Banner, banners, groups, type Item, keyChangeNote, type Mark, mark, noteFor, noteKey, offersRetry, showsUnencryptedMark,
  textOf,
} from '../../kit/conversation';
import { chatTitle, type ChatMessage } from '../../kit/models';
import { t } from '../../l10n/strings';
import { useModel } from '../modelContext';
import { useRoute } from '../routeStore';
import { type Colors, useTheme } from '../theme';
import Composer from './Composer';
import { MONOSPACE } from './ContactInfo';
import { AlertDialog } from './Sheet';
import { dayString, failureString, textString, timeString } from './texts';

const TIME_ZONE = Intl.DateTimeFormat().resolvedOptions().timeZone;

const MARK_ICONS: Record<Mark, keyof typeof Ionicons.glyphMap> = {
  clock: 'time-outline',
  oneTick: 'checkmark',
  twoTicks: 'checkmark-circle-outline',
  warning: 'warning-outline',
};

export default function ConversationScreen({ target, showsBack }: { target: ChatTarget; showsBack: boolean }) {
  const model = useModel();
  const routes = useRoute();
  const { colors } = useTheme();
  const [draft, setDraft] = useState('');
  const [decisionFailed, setDecisionFailed] = useState(false);
  const [callFailed, setCallFailed] = useState(false);
  const scroll = useRef<ScrollViewInstance>(null);

  const chat = model.store.chat(target.user, target.peer);
  const messages = chat ? model.store.messages(chat.id) : [];
  const trust = model.chat.trust(target.user, target.peer);
  const title = chat ? chatTitle(chat) : target.peer;

  // Opening the chat, and every message that comes while it is open, marks it read.
  useEffect(() => {
    if (chat && chat.unread > 0) model.chat.markRead(chat);
  }, [chat, messages.length, model]);

  const send = () => {
    const text = draft;
    if (text.trim() === '') return;
    setDraft('');
    void model.chat.send(text, target.peer, target.user);
  };

  const startCall = (video: boolean) => {
    // Through the model: while this dial is on its way the buttons are disabled and another tap does nothing.
    model.dial(target.peer, target.user, video).catch(() => setCallFailed(true));
  };

  const decide = (accept: boolean) => {
    const decision = accept
      ? model.chat.acceptKeyChange(target.user, target.peer)
      : model.chat.rejectKeyChange(target.user, target.peer);
    decision.then(() => setDecisionFailed(false), () => setDecisionFailed(true));
  };

  const back = () => routes.update((route) => void (route.chat = null));
  const info = () => routes.update((route) => void (route.showsContact = true));

  const tools = (
    <View style={[styles.tools, { backgroundColor: colors.fill }]}>
      <ToolButton icon="information-circle-outline" label={t('conv.info')} onPress={info} testID="conv-info" colors={colors} />
      <ToolButton icon="call-outline" label={t('conv.call.voice')} onPress={() => startCall(false)} disabled={model.dialing} testID="conv-call-voice" colors={colors} />
      <ToolButton icon="videocam-outline" label={t('conv.call.video')} onPress={() => startCall(true)} disabled={model.dialing} testID="conv-call-video" colors={colors} />
    </View>
  );

  return (
    <View style={[styles.fill, { backgroundColor: colors.background }]} testID="conversation">
      {showsBack ? (
        <>
          <View style={styles.toolbar}>
            <Pressable
              onPress={back}
              accessibilityRole="button"
              accessibilityLabel={t('tab.chats')}
              testID="conv-back"
              style={[styles.round, { backgroundColor: colors.fill }]}
            >
              <Ionicons name="chevron-back" size={22} color={colors.text} />
            </Pressable>
            {tools}
          </View>
          <Text style={[styles.largeTitle, { color: colors.text }]} accessibilityRole="header" numberOfLines={1} testID="conv-title">
            {title}
          </Text>
        </>
      ) : (
        <View style={[styles.toolbar, styles.inlineBar]}>
          <Text style={[styles.inlineTitle, { color: colors.text }]} accessibilityRole="header" numberOfLines={1} testID="conv-title">
            {title}
          </Text>
          {tools}
        </View>
      )}
      <Text style={[styles.note, { color: colors.secondary }]} testID="conv-note">
        {t(noteKey(noteFor(messages)))}
      </Text>
      {banners(trust).map((banner, index) => (
        <KeyChangeBanner
          key={index}
          banner={banner}
          decisionFailed={decisionFailed}
          note={keyChangeNote(model.chat.keyChangeFailure(target.user, target.peer))}
          decide={decide}
          colors={colors}
        />
      ))}
      <ScrollView
        ref={scroll}
        style={styles.fill}
        contentContainerStyle={styles.transcript}
        onContentSizeChange={() => scroll.current?.scrollToEnd({ animated: false })}
        testID="transcript"
      >
        {groups(messages, TIME_ZONE).map((group) => (
          <View key={group.day} style={styles.group}>
            <Text style={[styles.day, { color: colors.secondary }]} testID="day-separator">
              {dayString(group.day)}
            </Text>
            {group.items.map((item) => (
              <Bubble key={item.message.id} item={item} retry={() => void model.chat.retry(item.message)} colors={colors} />
            ))}
          </View>
        ))}
      </ScrollView>
      <View style={[styles.divider, { backgroundColor: colors.separator }]} />
      <Composer text={draft} onChangeText={setDraft} limit={model.chat.textLimit(target.user)} send={send} />
      {callFailed ? (
        <AlertDialog
          title={t('calls.failed.title')}
          message={t('calls.callback.failed')}
          button={t('calls.ok')}
          onClose={() => setCallFailed(false)}
        />
      ) : null}
    </View>
  );
}

function ToolButton(props: {
  icon: keyof typeof Ionicons.glyphMap;
  label: string;
  onPress: () => void;
  disabled?: boolean;
  testID: string;
  colors: Colors;
}) {
  return (
    <Pressable
      onPress={props.onPress}
      disabled={props.disabled}
      accessibilityRole="button"
      accessibilityLabel={props.label}
      accessibilityState={{ disabled: !!props.disabled }}
      testID={props.testID}
      style={styles.tool}
    >
      <Ionicons name={props.icon} size={24} color={props.disabled ? props.colors.secondary : props.colors.text} />
    </Pressable>
  );
}

function KeyChangeBanner(props: {
  banner: Banner;
  decisionFailed: boolean;
  note: ReturnType<typeof keyChangeNote>;
  decide: (accept: boolean) => void;
  colors: Colors;
}) {
  const { banner, colors } = props;
  if (banner.kind === 'none') return null;
  return (
    <View style={[styles.banner, { backgroundColor: colors.banner }]} testID="key-change-banner">
      <View style={styles.bannerTitleRow}>
        <Ionicons name="shield-outline" size={16} color={colors.text} />
        <Text style={[styles.bannerTitle, { color: colors.text }]}>{t('conv.keychange.title')}</Text>
      </View>
      <Text style={[styles.caption, { color: colors.secondary }]}>{t('conv.keychange.number')}</Text>
      <Text selectable style={[styles.caption, { color: colors.text, fontFamily: MONOSPACE }]} testID="key-change-number">
        {banner.safetyNumber}
      </Text>
      {props.decisionFailed ? <Text style={[styles.caption, { color: colors.red }]}>{t('conv.keychange.failed')}</Text> : null}
      {props.note ? <Text style={[styles.caption, { color: colors.red }]}>{textString(props.note)}</Text> : null}
      <View style={styles.bannerButtons}>
        <Pressable onPress={() => props.decide(true)} accessibilityRole="button" testID="key-change-accept">
          <Text style={[styles.bannerButton, { color: colors.accent }]}>{t('conv.keychange.accept')}</Text>
        </Pressable>
        <Pressable onPress={() => props.decide(false)} accessibilityRole="button" testID="key-change-reject">
          <Text style={[styles.bannerButton, { color: colors.red }]}>{t('conv.keychange.reject')}</Text>
        </Pressable>
      </View>
    </View>
  );
}

function Bubble({ item, retry, colors }: { item: Item; retry: () => void; colors: Colors }) {
  const message: ChatMessage = item.message;
  const trailing = item.side === 'trailing';
  const text = textOf(message);
  const systemLike = text.kind !== 'raw';
  const background = message.isSystem ? colors.systemBubble : message.outgoing ? colors.accent : colors.bubble;
  const markOf = mark(message);
  const failed = failureString(message);
  return (
    <View style={[styles.item, trailing ? styles.trailing : styles.leading]} testID={`bubble-${message.id}`}>
      <View style={[styles.bubble, { backgroundColor: background }]}>
        <Text
          style={[
            styles.bubbleText,
            systemLike ? { color: colors.secondary, fontStyle: 'italic' } : { color: message.outgoing ? '#FFFFFF' : colors.text },
          ]}
          testID="message-text"
        >
          {textString(text)}
        </Text>
      </View>
      {showsUnencryptedMark(message) ? (
        <View style={styles.footer} testID="unencrypted-mark">
          <Ionicons name="lock-open-outline" size={11} color={colors.orange} />
          <Text style={[styles.footerText, { color: colors.orange }]}>{t('conv.unencrypted')}</Text>
        </View>
      ) : null}
      <View style={styles.footer}>
        <Text style={[styles.footerText, { color: colors.secondary }]}>{timeString(message.date)}</Text>
        {markOf ? (
          <Ionicons
            name={MARK_ICONS[markOf]}
            size={12}
            color={markOf === 'warning' ? colors.red : colors.secondary}
            testID={`mark-${markOf}`}
            accessibilityLabel={markOf}
          />
        ) : null}
      </View>
      {failed !== null ? (
        <Text style={[styles.footerText, { color: colors.red }]} testID="message-failure">
          {failed}
        </Text>
      ) : null}
      {offersRetry(message) ? (
        <Pressable onPress={retry} accessibilityRole="button" testID="message-retry">
          <Text style={[styles.caption, { color: colors.accent }]}>{t('conv.retry')}</Text>
        </Pressable>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  fill: { flex: 1 },
  toolbar: { flexDirection: 'row', justifyContent: 'space-between', alignItems: 'center', paddingHorizontal: 16, paddingTop: 8 },
  inlineBar: { paddingBottom: 4 },
  round: { width: 40, height: 40, borderRadius: 20, alignItems: 'center', justifyContent: 'center' },
  tools: { flexDirection: 'row', borderRadius: 20, paddingHorizontal: 6, height: 40, alignItems: 'center' },
  tool: { paddingHorizontal: 10, height: 40, justifyContent: 'center' },
  largeTitle: { fontSize: 34, fontWeight: '700', paddingHorizontal: 20, paddingTop: 4 },
  inlineTitle: { flex: 1, fontSize: 17, fontWeight: '600', textAlign: 'center', paddingLeft: 120 },
  note: { fontSize: 12, textAlign: 'center', paddingVertical: 4 },
  banner: { padding: 10, gap: 6 },
  bannerTitleRow: { flexDirection: 'row', alignItems: 'center', gap: 6 },
  bannerTitle: { fontSize: 15, fontWeight: '700' },
  bannerButtons: { flexDirection: 'row', gap: 20 },
  bannerButton: { fontSize: 15 },
  caption: { fontSize: 12 },
  transcript: { paddingHorizontal: 10, paddingBottom: 8, gap: 6 },
  group: { gap: 6 },
  day: { fontSize: 12, textAlign: 'center', paddingTop: 8 },
  item: { maxWidth: '85%', gap: 2 },
  leading: { alignSelf: 'flex-start', alignItems: 'flex-start' },
  trailing: { alignSelf: 'flex-end', alignItems: 'flex-end' },
  bubble: { paddingHorizontal: 12, paddingVertical: 8, borderRadius: 16 },
  bubbleText: { fontSize: 17 },
  footer: { flexDirection: 'row', alignItems: 'center', gap: 4 },
  footerText: { fontSize: 11 },
  divider: { height: StyleSheet.hairlineWidth },
});
