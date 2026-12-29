/* Prints the layout of the C header as the C compiler sees it: one line per struct size, per
 * field offset and per constant, sorted by name. tests/layout.rs compares it with types.rs. */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "wisesip.h"

#define MAX_LINES 512

static char lines[MAX_LINES][96];
static int count;

static void add(const char *name, unsigned long long value) {
  if (count == MAX_LINES) {
    fprintf(stderr, "too many lines\n");
    exit(2);
  }
  snprintf(lines[count++], sizeof lines[0], "%s=%llu", name, value);
}

#define SIZE(type) add(#type ".size", (unsigned long long)sizeof(type))
#define FIELD(type, field) add(#type "." #field, (unsigned long long)offsetof(type, field))
#define CONSTANT(name) add(#name, (unsigned long long)(name))

static int by_name(const void *a, const void *b) { return strcmp(a, b); }

int main(void) {
  /* The declarations of these have the signatures the Core exports. Only their types are used:
   * the functions themselves are not linked into this program. */
  WsStatus (*callbacks_close)(uint32_t) = (__typeof__(ws_callbacks_close) *)0;
  (void)callbacks_close;
  WsStatus (*set_ice_servers)(WsPhone *, const WsIceServer *const *, size_t) =
      (__typeof__(ws_phone_set_ice_servers) *)0;
  (void)set_ice_servers;
  WsStatus (*network_changed)(WsPhone *) = (__typeof__(ws_phone_network_changed) *)0;
  (void)network_changed;
  SIZE(WsRegistration);
  FIELD(WsRegistration, struct_size);
  FIELD(WsRegistration, state);
  FIELD(WsRegistration, sip_status);
  FIELD(WsRegistration, expires_s);
  FIELD(WsRegistration, reason);
  SIZE(WsCallInfo);
  FIELD(WsCallInfo, struct_size);
  FIELD(WsCallInfo, direction);
  FIELD(WsCallInfo, id);
  FIELD(WsCallInfo, state);
  FIELD(WsCallInfo, video);
  FIELD(WsCallInfo, held);
  FIELD(WsCallInfo, remote_held);
  FIELD(WsCallInfo, answered);
  FIELD(WsCallInfo, end);
  FIELD(WsCallInfo, sip_status);
  FIELD(WsCallInfo, reserved);
  FIELD(WsCallInfo, remote);
  FIELD(WsCallInfo, reason);
  FIELD(WsCallInfo, report);
  FIELD(WsCallInfo, sip_call_id);
  SIZE(WsEvent);
  FIELD(WsEvent, struct_size);
  FIELD(WsEvent, kind);
  FIELD(WsEvent, change);
  FIELD(WsEvent, reserved);
  FIELD(WsEvent, registration);
  FIELD(WsEvent, call);
  FIELD(WsEvent, message_id);
  FIELD(WsEvent, from);
  FIELD(WsEvent, display_name);
  FIELD(WsEvent, content_type);
  FIELD(WsEvent, body);
  FIELD(WsEvent, body_len);
  FIELD(WsEvent, date);
  FIELD(WsEvent, message_status);
  FIELD(WsEvent, message_reserved);
  FIELD(WsEvent, message_reason);
  FIELD(WsEvent, safety_number);
  FIELD(WsEvent, ice_stream);
  FIELD(WsEvent, ice_reserved);
  SIZE(WsCallbacks);
  FIELD(WsCallbacks, struct_size);
  FIELD(WsCallbacks, reserved);
  FIELD(WsCallbacks, context);
  FIELD(WsCallbacks, on_event);
  FIELD(WsCallbacks, on_audio);
  FIELD(WsCallbacks, on_video);
  SIZE(WsPhoneConfig);
  FIELD(WsPhoneConfig, struct_size);
  FIELD(WsPhoneConfig, transport);
  FIELD(WsPhoneConfig, user);
  FIELD(WsPhoneConfig, password);
  FIELD(WsPhoneConfig, domain);
  FIELD(WsPhoneConfig, port);
  FIELD(WsPhoneConfig, reserved);
  FIELD(WsPhoneConfig, playback_rate);
  FIELD(WsPhoneConfig, outbound_proxy);
  FIELD(WsPhoneConfig, ca_file);
  FIELD(WsPhoneConfig, bridge);
  FIELD(WsPhoneConfig, tone_hz);
  FIELD(WsPhoneConfig, message_types);
  FIELD(WsPhoneConfig, e2e_key);
  FIELD(WsPhoneConfig, e2e_state);
  FIELD(WsPhoneConfig, e2e_state_len);
  FIELD(WsPhoneConfig, media_encryption);
  FIELD(WsPhoneConfig, key_exchange);
  FIELD(WsPhoneConfig, ice);
  FIELD(WsPhoneConfig, ice_reserved);
  FIELD(WsPhoneConfig, ice_servers);
  FIELD(WsPhoneConfig, ice_server_count);
  FIELD(WsPhoneConfig, network_changes);
  FIELD(WsPhoneConfig, network_reserved);
  SIZE(WsIceServer);
  FIELD(WsIceServer, struct_size);
  FIELD(WsIceServer, kind);
  FIELD(WsIceServer, host);
  FIELD(WsIceServer, port);
  FIELD(WsIceServer, reserved);
  FIELD(WsIceServer, username);
  FIELD(WsIceServer, password);
  SIZE(WsBridgeConfig);
  FIELD(WsBridgeConfig, struct_size);
  FIELD(WsBridgeConfig, playback_rate);
  FIELD(WsBridgeConfig, tone_hz);
  SIZE(WsBridgeCallbacks);
  FIELD(WsBridgeCallbacks, struct_size);
  FIELD(WsBridgeCallbacks, reserved);
  FIELD(WsBridgeCallbacks, context);
  FIELD(WsBridgeCallbacks, on_audio);
  FIELD(WsBridgeCallbacks, on_mode);
  SIZE(WsPicture);
  FIELD(WsPicture, struct_size);
  FIELD(WsPicture, format);
  FIELD(WsPicture, width);
  FIELD(WsPicture, height);
  FIELD(WsPicture, rotation);
  FIELD(WsPicture, reserved);
  FIELD(WsPicture, planes);
  FIELD(WsPicture, strides);
  SIZE(WsStats);
  FIELD(WsStats, struct_size);
  FIELD(WsStats, has_video);
  FIELD(WsStats, duration_ms);
  FIELD(WsStats, audio_rtp_sent);
  FIELD(WsStats, audio_rtp_received);
  FIELD(WsStats, audio_rtp_lost);
  FIELD(WsStats, video_rtp_sent);
  FIELD(WsStats, video_rtp_received);
  FIELD(WsStats, video_frames_encoded);
  FIELD(WsStats, video_frames_decoded);
  FIELD(WsStats, video_keyframes_sent);
  FIELD(WsStats, video_pli_sent);
  FIELD(WsStats, video_pli_received);
  FIELD(WsStats, video_bytes_sent);
  CONSTANT(WS_ABI_VERSION);
  CONSTANT(WS_OK);
  CONSTANT(WS_ERR_INVALID_ARGUMENT);
  CONSTANT(WS_ERR_STOPPED);
  CONSTANT(WS_ERR_NOT_REGISTERED);
  CONSTANT(WS_ERR_BUSY);
  CONSTANT(WS_ERR_NO_SUCH_CALL);
  CONSTANT(WS_ERR_WRONG_STATE);
  CONSTANT(WS_ERR_UNSUPPORTED);
  CONSTANT(WS_ERR_IN_CALLBACK);
  CONSTANT(WS_ERR_MERGED);
  CONSTANT(WS_ERR_NOT_MERGED);
  CONSTANT(WS_LEG_IDLE);
  CONSTANT(WS_LEG_HELD);
  CONSTANT(WS_LEG_PRIVATE);
  CONSTANT(WS_LEG_MERGED);
  CONSTANT(WS_TRANSPORT_UDP);
  CONSTANT(WS_TRANSPORT_TCP);
  CONSTANT(WS_TRANSPORT_TLS);
  CONSTANT(WS_MEDIA_ENCRYPTION_OFF);
  CONSTANT(WS_MEDIA_ENCRYPTION_OPTIONAL);
  CONSTANT(WS_MEDIA_ENCRYPTION_REQUIRED);
  CONSTANT(WS_KEY_EXCHANGE_SDES);
  CONSTANT(WS_KEY_EXCHANGE_DTLS);
  CONSTANT(WS_NETWORK_CHANGES_OFF);
  CONSTANT(WS_NETWORK_CHANGES_ON);
  CONSTANT(WS_ICE_OFF);
  CONSTANT(WS_ICE_ON);
  CONSTANT(WS_ICE_RELAY_ONLY);
  CONSTANT(WS_ICE_SERVER_STUN);
  CONSTANT(WS_ICE_SERVER_TURN_UDP);
  CONSTANT(WS_ICE_SERVER_TURN_TCP);
  CONSTANT(WS_ICE_SERVER_TURN_TLS);
  CONSTANT(WS_STREAM_AUDIO);
  CONSTANT(WS_STREAM_VIDEO);
  CONSTANT(WS_REG_REGISTERING);
  CONSTANT(WS_REG_REGISTERED);
  CONSTANT(WS_REG_FAILED);
  CONSTANT(WS_REG_LOST);
  CONSTANT(WS_REG_STOPPED);
  CONSTANT(WS_OUTGOING);
  CONSTANT(WS_INCOMING);
  CONSTANT(WS_CALL_CALLING);
  CONSTANT(WS_CALL_RINGING);
  CONSTANT(WS_CALL_INCOMING);
  CONSTANT(WS_CALL_ACTIVE);
  CONSTANT(WS_CALL_ENDED);
  CONSTANT(WS_END_LOCAL_HANGUP);
  CONSTANT(WS_END_REMOTE_HANGUP);
  CONSTANT(WS_END_DECLINED);
  CONSTANT(WS_END_BUSY);
  CONSTANT(WS_END_NOT_FOUND);
  CONSTANT(WS_END_REJECTED);
  CONSTANT(WS_END_NO_ANSWER);
  CONSTANT(WS_END_CANCELLED);
  CONSTANT(WS_END_MISSED);
  CONSTANT(WS_END_LOCAL_DECLINED);
  CONSTANT(WS_END_NETWORK);
  CONSTANT(WS_END_MEDIA);
  CONSTANT(WS_END_INVALID_TARGET);
  CONSTANT(WS_END_MEDIA_TIMEOUT);
  CONSTANT(WS_END_SESSION_EXPIRED);
  CONSTANT(WS_END_NO_ACK);
  CONSTANT(WS_END_REGISTRATION_LOST);
  CONSTANT(WS_END_PHONE_STOPPED);
  CONSTANT(WS_EVENT_REGISTRATION);
  CONSTANT(WS_EVENT_CALL);
  CONSTANT(WS_EVENT_STOPPED);
  CONSTANT(WS_EVENT_MESSAGE_SENT);
  CONSTANT(WS_EVENT_MESSAGE_FAILED);
  CONSTANT(WS_EVENT_MESSAGE_RECEIVED);
  CONSTANT(WS_EVENT_E2E_TEXT);
  CONSTANT(WS_EVENT_E2E_SENT);
  CONSTANT(WS_EVENT_E2E_DELIVERED);
  CONSTANT(WS_EVENT_E2E_FAILED);
  CONSTANT(WS_EVENT_E2E_TRUSTED);
  CONSTANT(WS_EVENT_E2E_KEY_CHANGED);
  CONSTANT(WS_EVENT_E2E_UNDECRYPTABLE);
  CONSTANT(WS_EVENT_E2E_STATE_CHANGED);
  CONSTANT(WS_CHANGE_CREATED);
  CONSTANT(WS_CHANGE_RINGING);
  CONSTANT(WS_CHANGE_ANSWERED);
  CONSTANT(WS_CHANGE_HELD);
  CONSTANT(WS_CHANGE_RESUMED);
  CONSTANT(WS_CHANGE_REMOTE_HELD);
  CONSTANT(WS_CHANGE_REMOTE_RESUMED);
  CONSTANT(WS_CHANGE_HOLD_FAILED);
  CONSTANT(WS_CHANGE_ENDED);
  CONSTANT(WS_CHANGE_ICE_INTERRUPTED);
  CONSTANT(WS_CHANGE_ICE_FAILED);
  CONSTANT(WS_CHANGE_ICE_RESTORED);
  CONSTANT(WS_PIXEL_I420);
  CONSTANT(WS_PIXEL_NV12);
  CONSTANT(WS_PIXEL_NV21);
  CONSTANT(WS_PIXEL_BGRA);
  CONSTANT(WS_PIXEL_RGBA);

  qsort(lines, (size_t)count, sizeof lines[0], by_name);
  for (int i = 0; i < count; i++) puts(lines[i]);
  return 0;
}
