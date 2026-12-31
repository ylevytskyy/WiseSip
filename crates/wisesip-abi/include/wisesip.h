/* WiseSip C ABI, version 2: one Phone (one registration), its calls, and live media.
 *
 * This file is the contract between the Core and every Platform SDK. The shipped header
 * crates/wisesip-abi/include/wisesip.h is a byte-for-byte copy of it (a test compares them).
 *
 * THREADS. Every function may be called from any thread. Callbacks arrive on threads of the
 * Core, never on the caller's: on_event one event at a time, in order; on_audio and on_video on
 * the audio and video threads of the running call. Inside a callback only these may be called:
 * ws_frame_*, ws_status_text, ws_abi_version, ws_phone_push_audio, ws_phone_push_video,
 * ws_bridge_push_audio, ws_phone_set_muted, ws_phone_set_camera_enabled,
 * ws_phone_set_ice_servers, ws_phone_network_changed, and the commands ws_phone_dial and ws_call_*
 * except ws_call_stats.
 * ws_phone_stop, ws_bridge_stop, ws_call_stats, ws_callbacks_close and the functions ws_e2e_*
 * called inside a callback do nothing and return WS_ERR_IN_CALLBACK.
 *
 * WHAT WAITS. ws_phone_stop waits for that phone's on_event, on_audio and on_video, and for an
 * on_mode that names that phone and is running; modes that are still to be told are dropped.
 * ws_bridge_stop answers WS_ERR_WRONG_STATE at once while a started phone names the bridge;
 * otherwise it waits for the bridge's on_audio. ws_call_stats waits for that phone's on_audio and
 * on_video (up to 2 s). ws_callbacks_close waits for the callbacks that run, up to its limit.
 * ws_e2e_send_text, ws_e2e_accept_identity and ws_e2e_reject_identity wait for the on_event of
 * WS_EVENT_E2E_STATE_CHANGED that their change makes, and ws_e2e_safety_number and ws_e2e_export
 * wait for such an on_event that is running or still queued (the phone's E2E engine goes on only after that
 * on_event has returned, so that the state it tells is kept before anything that depends on it
 * is sent). No other function waits for a callback.
 * Callbacks wait for each other too. An on_mode waits for on_events of the phone it names (see
 * ORDER). The on_event of a WS_CHANGE_ENDED waits for an on_mode that names its phone and is
 * running already (not for an earlier call's idle that starts meanwhile), and for the call's
 * on_audio and on_video; that of WS_EVENT_STOPPED for the phone's on_audio and on_video, and
 * other events of a call may. One on_audio or on_mode of a bridge
 * keeps back its others, for every phone. An on_audio that does not return can also keep back
 * what its phone does on the network, such as answering calls and sending pictures. After a
 * ws_call_stats, it can also keep back the far end's end of the call. Return quickly.
 * THE RULE. A callback must not wait for another callback, nor for a thread that is inside
 * ws_phone_stop, ws_bridge_stop, ws_call_stats, ws_callbacks_close or ws_e2e_* or that waits for a callback: whichever phones
 * and bridges they are of, and neither directly nor through other threads, queues or locks. To
 * wait for a callback is to wait until it begins, returns or tells something (a call's end, a
 * mode). So an on_event waits for no on_mode, and no callback hands work to a main thread and
 * waits for it (as dispatch_sync does) if that thread may be waiting like this: hand the work
 * over and return.
 *
 * LIFETIME. Every pointer handed to a callback (the event, its strings, samples, the frame) is
 * valid only until the callback returns. A frame is kept longer with ws_frame_retain.
 * ws_phone_stop frees the phone: no other function may be running on it or be called on it
 * afterwards. The same holds for a WsBridge and ws_bridge_stop: no other function on that
 * bridge, and no ws_phone_start naming it, may run during or after ws_bridge_stop; a second
 * ws_bridge_stop on it is undefined. The one exception is what a callback may call (see THREADS)
 * until it returns, as the stops wait for it: on a phone, in that phone's callbacks and in an
 * on_mode that names it; ws_bridge_push_audio, in the bridge's callbacks and in those of its
 * phones. Nothing protects a bridge in a callback of any other phone.
 * The context of a bridge's callbacks, and what an on_mode uses, may be freed once
 * ws_bridge_stop has returned WS_OK; what it uses for one phone only, once the ws_phone_stop of
 * that phone has returned WS_OK.
 *
 * BRIDGE. Both bridge callbacks run on the bridge's own events thread, never on the clock thread
 * or inside a phone callback. What waits for that thread is bounded, except for one WS_LEG_IDLE
 * a call: the oldest audio is dropped, and of the modes of a call that are still to be told only
 * the oldest and the newest are kept, so an app may not be told a mode that another followed
 * soon. (The events of a phone are all kept: while its on_event does not return, they, and at
 * most these three modes a call, add up.) ws_phone_stop of a bridged phone removes it from the
 * bridge before it returns; after that no on_mode names it. ws_bridge_stop answers
 * WS_ERR_WRONG_STATE while a started phone still names the bridge, and WS_ERR_IN_CALLBACK inside
 * any callback; otherwise it ends the bridge's thread and frees the bridge. Routing a phone with
 * no active call answers WS_ERR_WRONG_STATE; a phone of no bridge, or of another bridge, answers
 * WS_ERR_INVALID_ARGUMENT.
 *
 * VERSIONING. Every struct that crosses the boundary starts with struct_size. The side that
 * fills a struct sets it to sizeof of its own definition; the side that reads uses only the
 * fields that lie inside struct_size. Fields are only ever appended, which is why a struct
 * refers to another by pointer and never holds it by value. Enum values are never renumbered;
 * a reader treats an unknown value as "unknown", never as an error.
 *
 * WHICH ERROR. WS_ERR_INVALID_ARGUMENT: a NULL that must not be NULL, text that is not UTF-8,
 * a struct_size too small, a plane that is NULL or a stride that is too small for the format,
 * an input number ws_phone_set_inputs does not list, an ICE server without a host, user name or
 * password that it needs. WS_ERR_UNSUPPORTED: a well-formed value outside the listed ones: a
 * transport, a sample rate, a channel count, a playback_rate, a pixel format, a width, a height,
 * a rotation, an ICE setting or a kind of ICE server.
 *
 * ORDER. The WS_CHANGE_CREATED event of a dialled call may be delivered before ws_phone_dial
 * has returned its id: an SDK makes its call object at whichever comes first and finds it by
 * id at the other. on_audio and on_video of a call may arrive before its WS_CHANGE_ANSWERED
 * event; their `call` is the id of the call the media belongs to.
 *
 * ORDER OF MODES. An on_mode begins only after every on_event of the phone it names has returned
 * that tells an event the bridge had taken into account when it changed the mode. So the mode of
 * an answer comes after WS_CHANGE_ANSWERED, the idle of an end after WS_CHANGE_ENDED, and a
 * call's mode never before the end of the call before it. The bridge takes each event into
 * account shortly after it happens: a mode that a command changes just then can come before
 * that event, and any mode can come after later events. The modes of a phone come in the order
 * in which they changed.
 * Which call a mode is of: the on_event of a call's WS_CHANGE_ENDED waits for an on_mode of its
 * phone that is running already, and the call's modes that are not told by then are dropped (a
 * short call may have only its idle). So none of the call's on_modes but its closing
 * WS_LEG_IDLE runs or begins once that on_event has begun. The idle of an earlier call may start
 * meanwhile and overlap it. So a WS_LEG_HELD, WS_LEG_PRIVATE or
 * WS_LEG_MERGED is always of the phone's call that has been told as answered and not as ended.
 * A WS_LEG_IDLE is always of a call that has been told as ended, and never of one that has not:
 * it can come when the next call is already active, before that call's first mode. An app
 * ignores it then, and takes a call as idle from its WS_CHANGE_ENDED on. (An idle that always
 * came before the next call's events would make them wait for the callbacks of other phones.)
 *
 * STRINGS are UTF-8, NUL-terminated, never NULL when they come from the Core ("" when empty).
 *
 * THE CALL INVARIANT. Every WsCallId that the Core hands out (by ws_phone_dial or by a
 * WS_EVENT_CALL with change WS_CHANGE_CREATED) gets exactly one WS_EVENT_CALL with state
 * WS_CALL_ENDED, and that is the last event of that call. After WS_EVENT_STOPPED no callback of
 * the phone arrives; an on_mode of its bridge can still name it until ws_phone_stop returns.
 */
#ifndef WISESIP_H
#define WISESIP_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define WS_ABI_VERSION 2

typedef struct WsPhone WsPhone;
typedef struct WsFrame WsFrame; /* one decoded picture, I420 640x480 */
typedef struct WsBridge WsBridge; /* the audio hub of several phones; see ws_bridge_start */
typedef uint64_t WsCallId;      /* unique within one phone, starts at 1, never reused; 0: none */
typedef int32_t WsStatus;

/* WsStatus */
enum {
  WS_OK = 0,
  WS_ERR_INVALID_ARGUMENT = 1, /* NULL, not UTF-8, struct_size too small, value out of range */
  WS_ERR_STOPPED = 2,          /* the phone has stopped */
  WS_ERR_NOT_REGISTERED = 3,   /* dial before the registration succeeded */
  WS_ERR_BUSY = 4,             /* dial while the phone has a call */
  WS_ERR_NO_SUCH_CALL = 5,     /* the id names no live call; from ws_bridge_*_call(s) also a live
                                  one that is not current: it does not prove that a call ended */
  WS_ERR_WRONG_STATE = 6,      /* e.g. answer a call that is not incoming, hold one not active */
  WS_ERR_UNSUPPORTED = 7,      /* a format, rate or size the Core does not take */
  WS_ERR_IN_CALLBACK = 8,      /* ws_phone_stop, ws_bridge_stop, ws_call_stats or ws_callbacks_close called inside a callback */
  WS_ERR_MERGED = 9,           /* ws_bridge_hold or ws_call_hold of a merged phone */
  WS_ERR_NOT_MERGED = 10       /* ws_bridge_split of a phone not merged; ws_bridge_merge of fewer
                                  than two phones with an active call */
};

/* WsPhoneConfig.transport */
enum {
  WS_TRANSPORT_UDP = 0,
  WS_TRANSPORT_TCP = 1,
  WS_TRANSPORT_TLS = 2 /* SIP over TLS (default port 5061); the registrar's certificate is verified */
};

/* WsPhoneConfig.media_encryption */
enum {
  WS_MEDIA_ENCRYPTION_OFF = 0,      /* plain RTP; a call that offers only SRTP is refused */
  WS_MEDIA_ENCRYPTION_OPTIONAL = 1, /* SRTP with a far end that can, else plain RTP. Who controls
                                       a SIP server on the way can make a new call plain */
  WS_MEDIA_ENCRYPTION_REQUIRED = 2  /* SRTP, or no call */
};

/* WsPhoneConfig.key_exchange: how the phone's own offers ask to agree on the SRTP keys */
enum {
  WS_KEY_EXCHANGE_SDES = 0, /* in the session description (RFC 4568): the SIP servers see them */
  WS_KEY_EXCHANGE_DTLS = 1  /* by a DTLS handshake on the media path (RFC 5763) */
};

/* WsPhoneConfig.network_changes: whether the phone goes on when the device changes its network */
enum {
  WS_NETWORK_CHANGES_OFF = 0,
  WS_NETWORK_CHANGES_ON = 1
};

/* WsPhoneConfig.ice: whether calls look for a way through routers (ICE, RFC 8445) */
enum {
  WS_ICE_OFF = 0,       /* media goes to the address in the far end's session description */
  WS_ICE_ON = 1,        /* the best way that works: direct, through routers, else by a TURN server */
  WS_ICE_RELAY_ONLY = 2 /* by a TURN server only: the session description and the media show the
                           far end no address of the phone (SIP's own headers still have it).
                           Without a relay there is no call */
};

/* WsIceServer.kind */
enum {
  WS_ICE_SERVER_STUN = 1,     /* tells the phone its public address, over UDP */
  WS_ICE_SERVER_TURN_UDP = 2, /* relays media; reached over UDP. Without a WS_ICE_SERVER_STUN it
                                 tells the public address too */
  WS_ICE_SERVER_TURN_TCP = 3, /* relays media; reached over TCP, for networks that block UDP */
  WS_ICE_SERVER_TURN_TLS = 4  /* the same over TLS; the server's certificate is verified */
};

/* WsEvent.ice_stream */
enum { WS_STREAM_AUDIO = 1, WS_STREAM_VIDEO = 2 };

/* WsRegistration.state */
enum {
  WS_REG_REGISTERING = 1,
  WS_REG_REGISTERED = 2,
  WS_REG_FAILED = 3, /* the registrar refused or did not answer; WS_EVENT_STOPPED follows */
  WS_REG_LOST = 4,   /* a refresh failed; WS_EVENT_STOPPED follows */
  WS_REG_STOPPED = 5 /* unregistered on ws_phone_stop */
};

/* WsCallInfo.direction */
enum { WS_OUTGOING = 1, WS_INCOMING = 2 };

/* WsCallInfo.state */
enum {
  WS_CALL_CALLING = 1,  /* outgoing, sent, nothing heard yet */
  WS_CALL_RINGING = 2,  /* outgoing, rings at the far end */
  WS_CALL_INCOMING = 3, /* incoming, rings here */
  WS_CALL_ACTIVE = 4,   /* answered; held and remote_held say whether media flows */
  WS_CALL_ENDED = 5     /* over; end says why */
};

/* WsCallInfo.end: why a call is over. 0 while it is not. */
enum {
  WS_END_LOCAL_HANGUP = 1,      /* answered call, we hung up */
  WS_END_REMOTE_HANGUP = 2,     /* the far end hung up: an answered call, or an outgoing one whose
                                   hang-up overtook its answer. That call was never active here:
                                   answered is 0, no WS_CHANGE_ANSWERED came, report is "" */
  WS_END_DECLINED = 3,          /* outgoing, refused by the far end: 603 */
  WS_END_BUSY = 4,              /* outgoing: 486 or 600 */
  WS_END_NOT_FOUND = 5,         /* outgoing: 404, 410, 480 or 604 */
  WS_END_REJECTED = 6,          /* outgoing: any other final status of 300 or more */
  WS_END_NO_ANSWER = 7,         /* outgoing: not answered within the answer timeout, or 408 */
  WS_END_CANCELLED = 8,         /* outgoing: we hung up before the answer */
  WS_END_MISSED = 9,            /* incoming: the caller gave up before we answered */
  WS_END_LOCAL_DECLINED = 10,   /* incoming: we declined or hung up before answering */
  WS_END_NETWORK = 11,          /* the request could not be sent or the connection broke */
  WS_END_MEDIA = 12,            /* no usable session description (ours or theirs; includes 488) */
  WS_END_INVALID_TARGET = 13,   /* the dialled target cannot be put on the wire */
  WS_END_MEDIA_TIMEOUT = 14,    /* answered call, the far end sent nothing for the media timeout */
  WS_END_SESSION_EXPIRED = 15,  /* answered call, the session timer ran out */
  WS_END_NO_ACK = 16,           /* we answered and the caller never acknowledged */
  WS_END_REGISTRATION_LOST = 17,/* the registration was lost while the call was up */
  WS_END_PHONE_STOPPED = 18     /* ws_phone_stop ended it */
};

/* WsEvent.kind */
enum { WS_EVENT_REGISTRATION = 1, WS_EVENT_CALL = 2, WS_EVENT_STOPPED = 3 };

/* WsEvent.change: what a WS_EVENT_CALL reports. 0 for the other kinds. */
enum {
  WS_CHANGE_CREATED = 1,        /* a new call: state is WS_CALL_CALLING or WS_CALL_INCOMING */
  WS_CHANGE_RINGING = 2,
  WS_CHANGE_ANSWERED = 3,       /* state is WS_CALL_ACTIVE; video says whether it has video */
  WS_CHANGE_HELD = 4,           /* the far end accepted our hold */
  WS_CHANGE_RESUMED = 5,        /* the far end accepted our resume */
  WS_CHANGE_REMOTE_HELD = 6,
  WS_CHANGE_REMOTE_RESUMED = 7,
  WS_CHANGE_HOLD_FAILED = 8,    /* our hold or resume did not happen; sip_status: the refusal,
                                   0 when it was not sent because another change was in flight */
  WS_CHANGE_ENDED = 9,          /* state is WS_CALL_ENDED */
  /* The way of one stream of a call with ICE; ice_stream says which. The call stays as it is. */
  WS_CHANGE_ICE_INTERRUPTED = 10, /* the far end has not answered on it for 15 s: what is sent may
                                   be lost. After 30 s without an answer the phone stops sending
                                   the stream for good; a call none of whose streams has a way then
                                   ends with WS_END_MEDIA_TIMEOUT, also while it is held */
  WS_CHANGE_ICE_FAILED = 11,    /* no way was found in 15 s. The phone looks for about 25 s more, but a
                                   call in which nothing is heard ends with WS_END_MEDIA_TIMEOUT
                                   30 s after the answer */
  WS_CHANGE_ICE_RESTORED = 12   /* there is a way again after one of the two */
};

typedef struct {
  uint32_t struct_size;
  int32_t state;      /* WS_REG_* */
  int32_t sip_status; /* of a refusal; 0 when there is none */
  uint32_t expires_s; /* when registered: the granted expiry in seconds */
  const char *reason; /* when failed or lost: why */
} WsRegistration;

typedef struct {
  uint32_t struct_size;
  int32_t direction;   /* WS_OUTGOING or WS_INCOMING */
  WsCallId id;
  int32_t state;       /* WS_CALL_* */
  int32_t video;       /* before the answer: 1 if video is offered; after: 1 if the call has it */
  int32_t held;        /* 1: we hold the call */
  int32_t remote_held; /* 1: the far end holds the call */
  int32_t answered;    /* 1 once the call has been WS_CALL_ACTIVE */
  int32_t end;         /* WS_END_* when state is WS_CALL_ENDED, else 0 */
  int32_t sip_status;  /* the status that ended the call or refused the hold; 0 when none */
  int32_t reserved;    /* 0 */
  const char *remote;  /* outgoing: the target as dialled; incoming: the caller's URI */
  const char *reason;  /* when ended: a sentence saying why; else "" */
  const char *report;  /* when an answered call has ended: the Core's report line; else "" */
  const char *sip_call_id; /* the Call-ID header of the call's INVITE */
} WsCallInfo;

typedef struct {
  uint32_t struct_size;
  int32_t kind;                /* WS_EVENT_* */
  int32_t change;              /* WS_CHANGE_* for WS_EVENT_CALL, else 0 */
  int32_t reserved;                   /* 0 */
  const WsRegistration *registration; /* the registration as it is now; never NULL */
  const WsCallInfo *call;             /* the call as it is now; NULL unless WS_EVENT_CALL */
  /* Appended for messages (WS_EVENT_MESSAGE_*). A caller whose WsEvent ends before a field does
   * not see it. Zero or NULL for the other kinds. EVERY POINTER OF THIS PART (from, display_name,
   * content_type, body, date, message_reason) IS VALID FOR THE DURATION OF THE CALLBACK ONLY:
   * copy what you keep before on_event returns. */
  uint64_t message_id;        /* MESSAGE_SENT, MESSAGE_FAILED: the id ws_phone_send_message gave */
  const char *from;           /* MESSAGE_RECEIVED: the sender's URI; control characters are '?' */
  const char *display_name;   /* MESSAGE_RECEIVED: NULL when the sender has none */
  const char *content_type;   /* MESSAGE_RECEIVED: e.g. "text/plain; charset=UTF-8" */
  const uint8_t *body;        /* MESSAGE_RECEIVED: the raw bytes; not NUL-terminated */
  size_t body_len;            /* MESSAGE_RECEIVED: at least 1 */
  const char *date;           /* MESSAGE_RECEIVED: the Date header; NULL when there is none */
  int32_t message_status;     /* MESSAGE_SENT: the 2xx; MESSAGE_FAILED: the refusal, 0 when
                                 there was none (timeout, lost transport, phone stopped) */
  int32_t message_reserved;   /* 0 */
  const char *message_reason; /* MESSAGE_FAILED: a sentence saying why */
  /* Appended for end-to-end text (WS_EVENT_E2E_*, below); same lifetime rule as the message part
   * above. A caller whose WsEvent ends before this field does not see it. NULL for every other
   * kind. */
  const char *safety_number;  /* E2E_TRUSTED, E2E_KEY_CHANGED: 60 digits in 12 groups of 5,
                                 separated by single spaces (71 characters) */
  /* Appended for ICE. A caller whose WsEvent ends before a field does not see it. */
  int32_t ice_stream;         /* WS_STREAM_* for WS_CHANGE_ICE_*, else 0 */
  int32_t ice_reserved;       /* 0 */
} WsEvent;

/* WsEvent.kind of messages. A message changes neither the registration nor a call: registration
 * is set as for any event and call is NULL. */
enum {
  WS_EVENT_MESSAGE_SENT = 4,     /* the far end took the message; message_id, message_status */
  WS_EVENT_MESSAGE_FAILED = 5,   /* not sent or not taken; message_id, message_status, message_reason.
                                    Every id ws_phone_send_message gave gets exactly one of the two,
                                    before WS_EVENT_STOPPED */
  WS_EVENT_MESSAGE_RECEIVED = 6  /* a MESSAGE that passed the receive checks (the registrar's
                                    address, an allowed Content-Type, the size cap, the rate) */
};

/* WsEvent.kind of end-to-end text (a phone started with WsPhoneConfig.e2e_key). The two E2E
 * Content-Types are handled inside the phone: they are never a WS_EVENT_MESSAGE_RECEIVED, and
 * the MESSAGEs the phone sends for E2E never get a WS_EVENT_MESSAGE_SENT or _FAILED. A plain
 * text/plain MESSAGE is still a WS_EVENT_MESSAGE_RECEIVED: show it as unencrypted. As for
 * messages, registration is set and call is NULL. Fields used, besides kind:
 *   message_id       E2E_TEXT: the sender's id of the text; E2E_SENT, E2E_DELIVERED, E2E_FAILED:
 *                    the id ws_e2e_send_text gave
 *   from             E2E_TEXT, E2E_TRUSTED, E2E_KEY_CHANGED, E2E_UNDECRYPTABLE: the peer, as
 *                    "user@host"
 *   body, body_len   E2E_TEXT: the text, UTF-8, not NUL-terminated; E2E_STATE_CHANGED: the state
 *                    (binary, not a string)
 *   message_status   E2E_SENT: the 2xx the PBX answered
 *   message_reason   E2E_FAILED: a sentence saying why
 *   safety_number    E2E_TRUSTED, E2E_KEY_CHANGED */
enum {
  WS_EVENT_E2E_TEXT = 7,          /* a text arrived, decrypted */
  WS_EVENT_E2E_SENT = 8,          /* the PBX took the encrypted text */
  WS_EVENT_E2E_DELIVERED = 9,     /* the far end decrypted it */
  WS_EVENT_E2E_FAILED = 10,       /* the text did not go */
  WS_EVENT_E2E_TRUSTED = 11,      /* the first identity seen for the peer is trusted */
  WS_EVENT_E2E_KEY_CHANGED = 12,  /* the peer shows another identity: ws_e2e_accept_identity or
                                     ws_e2e_reject_identity with this safety_number */
  WS_EVENT_E2E_UNDECRYPTABLE = 13, /* a message of the peer could not be decrypted */
  WS_EVENT_E2E_STATE_CHANGED = 14  /* the state changed: body, body_len is the new state, sealed
                                      with the key of the start (what ws_e2e_export would give,
                                      as e2e_state of the next start). Keep it before this
                                      callback returns: the phone sends nothing that depends on
                                      this state until it has. A crash after the return then
                                      restores a state that is not older than anything sent. */
};

typedef struct {
  uint32_t struct_size;
  uint32_t reserved; /* 0 */
  void *context;     /* handed back as the first argument of every callback */
  /* Required. */
  void (*on_event)(void *context, const WsEvent *event);
  /* May be NULL. Received audio: mono, signed 16-bit, `sample_rate` is the configured
   * playback_rate, `count` samples make 20 ms. */
  void (*on_audio)(void *context, WsCallId call, const int16_t *samples, size_t count,
                   uint32_t sample_rate);
  /* May be NULL. One decoded picture. */
  void (*on_video)(void *context, WsCallId call, const WsFrame *frame);
} WsCallbacks;

/* A STUN or TURN server (WsPhoneConfig.ice_servers, ws_phone_set_ice_servers). */
typedef struct {
  uint32_t struct_size;
  int32_t kind;         /* WS_ICE_SERVER_* */
  const char *host;     /* an address (IPv6 without brackets) or a name; no port, no "turn:" */
  uint16_t port;        /* 0: 3478 (5349 for WS_ICE_SERVER_TURN_TLS) */
  uint16_t reserved;    /* 0 */
  /* TURN only, where both are needed; ignored for WS_ICE_SERVER_STUN. No event, no reason and no
   * line that the Core logs has the password. */
  const char *username;
  const char *password;
} WsIceServer;

typedef struct {
  uint32_t struct_size;
  int32_t transport;      /* WS_TRANSPORT_* */
  const char *user;
  const char *password;
  const char *domain;     /* host name or address of the registrar */
  uint16_t port;          /* 0: 5060 (5061 for WS_TRANSPORT_TLS) */
  uint16_t reserved;      /* 0 */
  uint32_t playback_rate; /* rate of on_audio: 8000, 16000 or 48000; 0: 8000 */
  /* "host:port" or "host" (port 5060): every request is sent there instead of to `domain`,
   * which still names the user's address. NULL or "": none. */
  const char *outbound_proxy;
  /* For WS_TRANSPORT_TLS, and with ICE for WS_ICE_SERVER_TURN_TLS: path of a PEM file with the
   * certificate(s) of a CA to trust besides the operating system's roots (a private CA). NULL or
   * "": the OS roots alone. On Android those are read through WiseSip's JNI library: an app without
   * it needs this file. A file that cannot be read or holds no certificate fails the registration of
   * a phone that needs it, not ws_phone_start. */
  const char *ca_file;
  /* NULL: the phone's own audio, as before. Set: its audio goes through the Bridge,
   * ws_phone_push_audio answers WS_ERR_WRONG_STATE, the audio of ws_phone_set_inputs is ignored
   * and on_audio is not called for it. */
  WsBridge *bridge;
  /* The tone of audio input 1 of ws_phone_set_inputs, in Hz; 0: 440. */
  uint32_t tone_hz;
  /* The Content-Types of the MESSAGEs the phone accepts, separated by commas ("text/plain,
   * application/json"); parameters are ignored when matching, any other type is refused with 415.
   * NULL or "" in a struct that reaches this field: "text/plain". A struct_size that ends before
   * this field (a caller built against an older header, which never shows a message): the phone
   * accepts no message, every MESSAGE gets 415 and no event. An entry that is not type/subtype
   * makes ws_phone_start answer WS_ERR_INVALID_ARGUMENT. */
  const char *message_types;
  /* End-to-end text, chosen when the phone starts; a struct_size that ends before e2e_key gets
   * no E2E, as before. e2e_key: 32 bytes, the app's key that seals the exported state; NULL: E2E
   * off, and the two fields below are ignored. e2e_state, e2e_state_len: a blob that
   * ws_e2e_export gave, made with the same key; NULL: a new identity. A blob that is empty, was
   * made with another key or is damaged makes ws_phone_start answer WS_ERR_INVALID_ARGUMENT.
   * A phone with E2E also accepts the two E2E Content-Types, besides message_types. A library
   * built without E2E answers WS_ERR_UNSUPPORTED to a non-NULL e2e_key. The key and the blob
   * are copied before ws_phone_start returns. */
  const uint8_t *e2e_key;
  const uint8_t *e2e_state;
  size_t e2e_state_len;
  /* Encrypted media, chosen when the phone starts; a struct_size that ends before a field reads
   * it as 0: Off, SDES. An unknown value makes ws_phone_start answer WS_ERR_UNSUPPORTED.
   * Anything but Off needs WS_TRANSPORT_TLS. Over another transport, or in a library built
   * without SRTP (or, for WS_KEY_EXCHANGE_DTLS, without DTLS), the phone starts, connects to
   * nothing and tells a WS_REG_FAILED whose reason says which it is; WS_EVENT_STOPPED follows.
   * key_exchange is for the offers the phone makes: an offer it gets is answered with the keys
   * it asks for, if the library has both. With Off it has no effect, but must be a
   * known value. */
  int32_t media_encryption;
  int32_t key_exchange;
  /* ICE, chosen when the phone starts; a struct_size that ends before a field reads it as 0: Off,
   * no servers. An unknown value makes ws_phone_start answer WS_ERR_UNSUPPORTED. ICE works over
   * every transport and with every media_encryption. A far end without ICE is called as without
   * it, but with the public address that a server told, if any.
   * With WS_ICE_RELAY_ONLY a call that gets no relay ends with WS_END_MEDIA; the phone starts
   * without a TURN server all the same, as ws_phone_set_ice_servers may bring one. A library older
   * than this header does not know the field and calls without ICE, past the relay too: it does not
   * export ws_phone_set_ice_servers either, so look for that first if the library may be older. */
  int32_t ice;
  int32_t ice_reserved; /* 0 */
  /* ice_server_count pointers to the servers that the phone asks when a call begins, copied before
   * ws_phone_start returns; NULL is allowed when the count is 0. At most one of them is a
   * WS_ICE_SERVER_STUN. Of the TURN servers the first that gives a relay has the call: those over
   * UDP are asked first, the others when none has answered over UDP within 0.2 s. A server that
   * does not answer, or refuses the password, is left out, and no event says so.
   * The list must be right with WS_ICE_OFF too, but has no effect then. WS_ERR_INVALID_ARGUMENT: a
   * NULL pointer, a struct_size too small, a host that is neither an address nor a name, a TURN
   * server without a user name or password. WS_ERR_UNSUPPORTED: an unknown kind, a second
   * WS_ICE_SERVER_STUN, WS_ICE_SERVER_TURN_TLS in a library built without TLS. */
  const WsIceServer *const *ice_servers;
  size_t ice_server_count;
  /* What the phone does when the device moves to another network (Wi-Fi to mobile data), chosen when
   * it starts; a struct_size that ends before the field reads it as Off. An unknown value makes
   * ws_phone_start answer WS_ERR_UNSUPPORTED. Off: a phone that loses its connection to the server
   * stops (WS_REG_LOST, WS_EVENT_STOPPED). On: the app says with ws_phone_network_changed when there is
   * another network, and the phone goes on from there. A phone that has registered and then loses its
   * connection waits 30 s for that, and stops when it does not come; the library does not watch
   * the networks of the device itself. It works with and without ICE. A library older than this
   * header does not know the field and stops as with Off; it does not export
   * ws_phone_network_changed either. */
  int32_t network_changes; /* WS_NETWORK_CHANGES_* */
  int32_t network_reserved; /* 0 */
} WsPhoneConfig;

/* WsPicture.format */
enum {
  WS_PIXEL_I420 = 1, /* planes Y, U, V */
  WS_PIXEL_NV12 = 2, /* planes Y, interleaved UV */
  WS_PIXEL_NV21 = 3, /* planes Y, interleaved VU */
  WS_PIXEL_BGRA = 4, /* one plane, 4 bytes per pixel: B, G, R, A */
  WS_PIXEL_RGBA = 5  /* one plane, 4 bytes per pixel: R, G, B, A */
};

/* One captured picture, as the platform's camera gives it. */
typedef struct {
  uint32_t struct_size;
  int32_t format;           /* WS_PIXEL_* */
  uint32_t width;           /* 16 to 4096, even */
  uint32_t height;          /* 16 to 4096, even */
  int32_t rotation;         /* degrees clockwise that make it upright: 0, 90, 180 or 270 */
  int32_t reserved;         /* 0 */
  const uint8_t *planes[3]; /* unused planes are NULL */
  size_t strides[3];        /* bytes per row of each plane; 0 for unused planes */
} WsPicture;

typedef struct {
  uint32_t struct_size;
  int32_t has_video;
  uint64_t duration_ms;
  uint64_t audio_rtp_sent;
  uint64_t audio_rtp_received;
  uint64_t audio_rtp_lost;
  uint64_t video_rtp_sent;
  uint64_t video_rtp_received;
  uint64_t video_frames_encoded;
  uint64_t video_frames_decoded;
  uint64_t video_keyframes_sent;
  uint64_t video_pli_sent;
  uint64_t video_pli_received;
  uint64_t video_bytes_sent;
} WsStats;

/* ---- Library ------------------------------------------------------------------------------ */

/* WS_ABI_VERSION of the built library. An SDK refuses to run on a library whose version
 * differs from the header it was written against. */
uint32_t ws_abi_version(void);

/* A static English sentence for a status; "unknown status" for a value it does not know. */
const char *ws_status_text(WsStatus status);

/* ---- Phone -------------------------------------------------------------------------------- */

/* Start a phone and register it. Returns at once; a WS_EVENT_REGISTRATION with
 * WS_REG_REGISTERED or WS_REG_FAILED follows. On WS_OK *out is the phone; otherwise *out is
 * NULL. The inputs start as the feeds (audio 0, video 0 of ws_phone_set_inputs). Until the
 * registration has succeeded, ws_phone_dial answers WS_ERR_NOT_REGISTERED and every ws_call_*
 * answers WS_ERR_NO_SUCH_CALL; the switches, inputs and ICE servers set meanwhile are kept. */
WsStatus ws_phone_start(const WsPhoneConfig *config, const WsCallbacks *callbacks,
                        WsPhone **out);

/* End any call, unregister, wait until WS_EVENT_STOPPED has been delivered, and free the
 * phone. No callback arrives after it returns. NULL is WS_ERR_INVALID_ARGUMENT. It ends the
 * sending of RTP for all the phone's calls before it waits. RTCP may continue. */
WsStatus ws_phone_stop(WsPhone *phone);

/* Call `target` ("1003" or a sip: URI). On WS_OK *out_call is the new call's id and a
 * WS_EVENT_CALL with WS_CHANGE_CREATED for it follows. */
WsStatus ws_phone_dial(WsPhone *phone, const char *target, bool video, WsCallId *out_call);

/* Local switches, no signalling: silence instead of the microphone; no pictures sent. They
 * hold from call to call. On a phone of a bridge, ws_phone_set_muted leaves only the microphone
 * out of what that phone's far end hears: the far end still hears the other merged calls, and
 * the other calls still hear the microphone. */
WsStatus ws_phone_set_muted(WsPhone *phone, bool muted);
/* enabled false: A picture already being encoded may still go out. */
WsStatus ws_phone_set_camera_enabled(WsPhone *phone, bool enabled);

/* What the next call sends. audio: 0 the feed (ws_phone_push_audio), 1 a 440 Hz tone,
 * 2 silence. video: 0 the feed (ws_phone_push_video), 1 the synthetic camera. */
WsStatus ws_phone_set_inputs(WsPhone *phone, int32_t audio, int32_t video);

/* Replace the phone's ICE servers, all of them (the passwords of TURN servers often expire): the
 * list and its errors are those of WsPhoneConfig.ice_servers, and an error changes nothing. Calls
 * that begin from now on ask the new servers; a call that has begun keeps what it got from the old
 * ones. count 0 leaves the phone without a server. It is copied before the function returns, which
 * waits for nothing. With WS_ICE_OFF it has no effect. WS_ERR_STOPPED once the phone has stopped.
 * A phone that started with a ca_file that cannot be read or holds no certificate, and needed none
 * then, takes a WS_ICE_SERVER_TURN_TLS here but never uses it.
 * It needs a library of the release of this header. ws_abi_version is 2 with and without it, so
 * it cannot tell: an older library does not export it. */
WsStatus ws_phone_set_ice_servers(WsPhone *phone, const WsIceServer *const *servers, size_t count);

/* The device is on another network now, and can reach the server from it: call it when the new network
 * is there, not when the old one goes. The phone connects anew, also when its old connection still
 * seems to work, and tries for 30 s. It registers again, which is told as another
 * WS_EVENT_REGISTRATION with WS_REG_REGISTERED, and takes back the address it had before. An answered
 * call goes on as the same call: the phone tells the far end its new address, with new ICE if it has
 * ICE, and nothing is heard until the far end has agreed. A call that nothing repairs ends with
 * WS_END_MEDIA_TIMEOUT. A call that has not been answered yet ends. Until the phone is connected
 * again, ws_phone_dial gives a call that ends at once with WS_END_NETWORK; a hold or resume
 * waits, and a hang-up ends the call at once.
 * It waits for nothing. Several calls in a row are one move, to the last network. A phone that
 * is still connecting or registering does it afterwards. WS_ERR_WRONG_STATE for a phone with
 * WS_NETWORK_CHANGES_OFF, WS_ERR_STOPPED once the phone has stopped.
 * It needs a library of the release of this header, as ws_phone_set_ice_servers does. */
WsStatus ws_phone_network_changed(WsPhone *phone);

/* WHAT IS SENT of what ws_phone_push_audio, ws_phone_push_video and ws_bridge_push_audio are given:
 * what counts is when the function is called, not when the sound or picture was captured. Old
 * sound that is pushed late is sent, so do not push a backlog. A push that is dropped may still
 * return WS_OK. A call sends nothing that was pushed before its media started. Pictures, and a
 * plain phone's sound, may go out before WS_CHANGE_ANSWERED is told; Bridge sound only once the
 * Bridge has handled the answer, and microphone sound queued until then is dropped. Push a
 * one-off picture or prompt again after WS_CHANGE_ANSWERED. After a hold, push it again when the
 * resume, focus or merge returns, and after each WS_CHANGE_RESUMED or WS_CHANGE_REMOTE_RESUMED:
 * what is pushed before sending goes on may be dropped. Push a picture again after the camera is
 * switched on.
 *
 * Captured audio: signed 16-bit, interleaved, `frames` sample frames of `channels` (1 or 2)
 * at `sample_rate` (8000, 16000, 44100 or 48000). The Core mixes it to mono and resamples it
 * to its own rate. At most 200 ms are kept; the oldest go first. */
WsStatus ws_phone_push_audio(WsPhone *phone, const int16_t *samples, size_t frames,
                             uint32_t sample_rate, uint32_t channels);

/* One captured picture. The Core turns it upright, scales it to fill 640x480 (cropping the
 * overflow evenly) and converts it to I420. The newest picture wins; at most 15 a second are
 * sent. WS_ERR_WRONG_STATE while the camera is disabled. */
WsStatus ws_phone_push_video(WsPhone *phone, const WsPicture *picture);

/* ---- Calls -------------------------------------------------------------------------------- */

WsStatus ws_call_answer(WsPhone *phone, WsCallId call, bool video);
WsStatus ws_call_decline(WsPhone *phone, WsCallId call); /* an incoming call that rings */
/* Ends the call whatever its state: cancels while it rings out, declines while it rings here,
 * hangs up once it is answered. An incoming call may be hung up right after its answer, before
 * the caller has acknowledged that (SIP's ACK). Its sound and pictures stop at once, but SIP
 * allows the hang-up to be sent only after the ACK. So if the ACK is late, WS_CHANGE_ENDED
 * comes up to about 2 s later. Until then the phone's line is busy: ws_phone_dial answers
 * WS_ERR_BUSY, and the next incoming call rings only after it. After that the hang-up is still
 * sent once the ACK comes, or once SIP gives the ACK up (32 s), unless the phone stops first.
 * A phone that is stopped, or loses its registration, waits for it for at most 2 s, and
 * WS_EVENT_STOPPED comes after that. If no ACK has come by then, ws_phone_stop ends the wait,
 * also when it is called only after WS_EVENT_STOPPED, and the hang-up is never sent.
 * Once this has returned WS_OK, no RTP of the call is sent. RTCP, and received sound and
 * pictures, may continue until WS_CHANGE_ENDED. */
WsStatus ws_call_hang_up(WsPhone *phone, WsCallId call);
/* Hold an active call that is not held, and resume one that is. WS_ERR_WRONG_STATE otherwise.
 * On a phone of a bridge both are commands of the bridge, and the leg's mode says whether the
 * call is held. The hold of a private call is ws_bridge_hold, and of a merged one is refused
 * with WS_ERR_MERGED (split it first); the resume of a held call is ws_bridge_focus, which holds
 * the other calls. Once the hold is accepted nothing of the microphone and no new picture, of
 * the camera or the synthetic one, is given to the call any more, whatever the far end answers
 * to the hold on SIP, until a resume, ws_bridge_focus or ws_bridge_merge that names the phone.
 * Then both go on, unless ws_phone_set_muted or ws_phone_set_camera_enabled has them off.
 * The bridge tries a failed hold or resume on SIP twice more. On a phone of a bridge each
 * WS_CHANGE_HOLD_FAILED is an attempt that really failed. If SIP then still differs from the
 * mode, the same command given again answers WS_OK and tries SIP again, without changing the
 * mode: for the calls it names, and for a call that this focus or merge holds, if it changes
 * nothing else. After a ws_bridge_split, ws_bridge_focus of the private phone or a hold of the
 * held one does it. Commands for other calls never do, nor does one given while an attempt is
 * under way. Such a retry goes out 500 ms after the last failure at the earliest; a first
 * attempt is not delayed. Do not give the command again straight from a
 * WS_CHANGE_HOLD_FAILED: it would go on for as long as the far end refuses.
 * A hold or resume that cannot go out yet (a session refresh of ours is in flight, or it waits
 * after a 491) tells nothing of the wait. If the mode changes meanwhile, the latest one wins,
 * and nothing is sent or told when SIP is there already. */
WsStatus ws_call_hold(WsPhone *phone, WsCallId call);
WsStatus ws_call_resume(WsPhone *phone, WsCallId call);
WsStatus ws_call_send_dtmf(WsPhone *phone, WsCallId call, const char *digits); /* 0-9 * # A-D */

/* The counters of an answered call. WS_ERR_WRONG_STATE before the answer. May wait a few
 * milliseconds, or up to 2 s for a callback (see WHAT WAITS); do not call it on a real-time
 * thread. */
WsStatus ws_call_stats(WsPhone *phone, WsCallId call, WsStats *out);

/* ---- Frames ------------------------------------------------------------------------------- */

/* Keep a picture past its callback. Returns a frame the caller owns, to be given to
 * ws_frame_release exactly once; use the returned pointer, not the one passed in. Retaining
 * the frame of a callback copies it once; retaining a retained frame does not copy. */
WsFrame *ws_frame_retain(const WsFrame *frame);
void ws_frame_release(WsFrame *frame); /* NULL is ignored */

uint32_t ws_frame_width(const WsFrame *frame);
uint32_t ws_frame_height(const WsFrame *frame);

/* A plane of the I420 picture: 0 Y, 1 U, 2 V. *stride gets its bytes per row. NULL for
 * another plane number. */
const uint8_t *ws_frame_plane(const WsFrame *frame, int32_t plane, size_t *stride);

/* Write the picture into `dst` as `format`: WS_PIXEL_BGRA or WS_PIXEL_RGBA (alpha 255,
 * `dst_stride` bytes per row, at least 4 * width), WS_PIXEL_NV12 (Y rows then UV rows, each
 * `dst_stride` bytes, at least width) or WS_PIXEL_I420 (Y rows of `dst_stride`, then U rows
 * and V rows of dst_stride / 2). WS_ERR_INVALID_ARGUMENT when `dst_size` is too small. */
WsStatus ws_frame_copy(const WsFrame *frame, int32_t format, uint8_t *dst, size_t dst_size,
                       size_t dst_stride);

/* ---- Bridge ------------------------------------------------------------------------------- */

typedef struct {
  uint32_t struct_size;
  uint32_t playback_rate; /* as WsPhoneConfig.playback_rate */
  uint32_t tone_hz;       /* non-zero: the microphone is that tone instead of what is pushed */
} WsBridgeConfig;

/* WsBridgeCallbacks.on_mode: the mode of a phone's leg */
enum { WS_LEG_IDLE = 0, WS_LEG_HELD = 1, WS_LEG_PRIVATE = 2, WS_LEG_MERGED = 3 };

typedef struct {
  uint32_t struct_size;
  uint32_t reserved; /* 0 */
  void *context;     /* handed back as the first argument of every callback */
  void (*on_audio)(void *context, const int16_t *samples, size_t count, uint32_t sample_rate);
  void (*on_mode)(void *context, WsPhone *phone, int32_t mode); /* WS_LEG_* */
} WsBridgeCallbacks;

WsStatus ws_bridge_start(const WsBridgeConfig *config, const WsBridgeCallbacks *callbacks,
                         WsBridge **out);
WsStatus ws_bridge_stop(WsBridge *bridge);
WsStatus ws_bridge_push_audio(WsBridge *bridge, const int16_t *samples, size_t frames,
                              uint32_t sample_rate, uint32_t channels);
/* WHO HEARS WHAT. A far end that comes to hear the microphone, by a focus, a merge, a resume or
 * an unmute, hears nothing from it that was pushed before the command. A resume and an unmute on
 * a plain phone do the same. When a far end ends its own hold, this counts from when sending
 * goes on. After a hold on SIP, what is pushed before sending goes on may be dropped too. Calls
 * that could hear the microphone already are not cut. The queue keeps at most 200 ms. A call
 * that an answer puts on hold no longer hears the microphone. Merged far ends hear nothing from
 * each other that the Core had read before both were merged; the local speaker may. */
WsStatus ws_bridge_focus(WsBridge *bridge, WsPhone *phone);
WsStatus ws_bridge_merge(WsBridge *bridge, WsPhone *const *phones, size_t count);
WsStatus ws_bridge_split(WsBridge *bridge, WsPhone *phone);
WsStatus ws_bridge_hold(WsBridge *bridge, WsPhone *phone);

/* The four functions above act on the call that the phone has at that moment: one meant for a
 * call that has ended acts on the next, also while the WS_CHANGE_ENDED is still to be told. These
 * four name the call. They check it and change the routing in one step, and do and answer what
 * the function without the call does when it is the phone's current call (its newest active
 * call, else its newest that has not ended) and is active. Otherwise they change nothing:
 * WS_ERR_WRONG_STATE for a current call that is not active yet, WS_ERR_NO_SUCH_CALL for any
 * other. (ws_call_hold, unlike ws_bridge_hold_call, refuses a call that is held already.)
 * ws_bridge_merge_calls takes the call calls[i] of phones[i] and checks every pair first: a
 * pointer it does not take, then WS_ERR_NO_SUCH_CALL, come before any other error, wherever they
 * stand. The same pair given twice counts once; one phone with two different calls is
 * WS_ERR_NO_SUCH_CALL.
 * So WS_ERR_NO_SUCH_CALL does not prove that the call has ended: only its WS_CHANGE_ENDED does.
 * A live call that is not current, such as a dial that came while another call rang or was up,
 * gets it here; ws_call_hold and ws_call_resume answer WS_ERR_WRONG_STATE for that call.
 * These four need a library of the release of this header. ws_abi_version is 2 with and without
 * them, so it cannot tell: an older library does not export them.
 * A call id is unique within its phone only. It does not protect against a phone pointer that
 * has been freed, nor against one that a new phone has got since: see LIFETIME. */
WsStatus ws_bridge_focus_call(WsBridge *bridge, WsPhone *phone, WsCallId call);
WsStatus ws_bridge_split_call(WsBridge *bridge, WsPhone *phone, WsCallId call);
WsStatus ws_bridge_hold_call(WsBridge *bridge, WsPhone *phone, WsCallId call);
WsStatus ws_bridge_merge_calls(WsBridge *bridge, WsPhone *const *phones, const WsCallId *calls,
                               size_t count);

/* Close the gate in front of every callback, for good, and wait for the callbacks that run. For
 * an app that is about to end the code its callbacks live in, a language runtime that finalizes
 * (a Python interpreter at exit): a Core thread that calls into it then can crash the process,
 * also when a stop is still hanging. Call it last, after the stops.
 *
 * The gate is process-wide and one-way. From the first step of this call no callback begins any
 * more, on any thread: no on_event, on_audio, on_video or on_mode, of any phone or bridge, also
 * of one whose ws_phone_stop or ws_bridge_stop is running, and of one started later. A callback
 * that is skipped is not run and not kept for later: its event, samples, picture or mode is dropped.
 * Nothing opens the gate again.
 *
 * Then it waits, for at most timeout_ms milliseconds (0: it does not wait), for the callbacks
 * that had begun:
 *   WS_OK              no callback runs, and none will begin.
 *   WS_ERR_WRONG_STATE a callback still runs at the limit (a callback that never returns
 *                      keeps this answer for ever). The gate stays closed: no new callback
 *                      begins, and a later call waits again.
 *   WS_ERR_IN_CALLBACK inside a callback, as the stops answer it. It does nothing then: the
 *                      gate stays open, since a callback cannot wait for itself.
 * Any thread may call it, also several at once, with no handle: a stop that hangs may be about
 * to free the phone. The gate itself holds no lock while a callback runs, and this call waits for
 * a blocked callback only until its limit. What else waits for it is unchanged (see WHAT WAITS):
 * for example, a blocked on_audio holds up the end of its call, that phone's ws_phone_stop, and
 * ws_call_stats for up to 2 s. The cost of the gate for each callback is a load, a
 * compare-and-swap and a subtraction.
 *
 * It stops callbacks only: calls, media and registrations go on, and ws_phone_stop and
 * ws_bridge_stop still end and free what they stop (they do not wait for an event that was
 * skipped). What the callbacks promise is promised no longer once the gate is closed: THE CALL
 * INVARIANT (a call's WS_CHANGE_ENDED, WS_EVENT_STOPPED) is not told. A process that embeds
 * such a runtime and also uses this library itself loses its callbacks for good at that moment.
 * If a thread ends inside a callback without returning, the callback counts as running for ever.
 * This needs a library of the release of this header: ws_abi_version is 2 with and without
 * this function, so it cannot tell, and an older library does not export it. */
WsStatus ws_callbacks_close(uint32_t timeout_ms);

/* Send a message (a SIP MESSAGE, RFC 3428) to `target` ("1003" or a sip: URI). `content_type` is
 * e.g. "text/plain; charset=UTF-8"; `body` is body_len raw bytes, at least 1, at most 1300 over
 * UDP and 16384 over TCP and TLS. On WS_OK *out_message_id is the message's id and exactly one
 * WS_EVENT_MESSAGE_SENT or WS_EVENT_MESSAGE_FAILED for it follows (messages may be in flight
 * together, and their outcomes come in any order). NULL target, content_type, body or
 * out_message_id, an empty target, a body of length 0 or over the cap, a content_type that is
 * not type/subtype: WS_ERR_INVALID_ARGUMENT, and nothing is sent. WS_ERR_NOT_REGISTERED before
 * the registration has succeeded, WS_ERR_STOPPED after the phone has stopped. Works while a
 * call is up and does not touch it. It does not wait, so unlike the functions that stop or wait
 * it may also be called inside a callback. The body is copied before the function returns. */
WsStatus ws_phone_send_message(WsPhone *phone, const char *target, const char *content_type,
                               const uint8_t *body, size_t body_len, uint64_t *out_message_id);

/* End-to-end text. Every function here answers WS_ERR_WRONG_STATE on a phone started without
 * e2e_key, WS_ERR_NOT_REGISTERED before the registration has succeeded and WS_ERR_STOPPED after
 * the phone has stopped, and WS_ERR_IN_CALLBACK inside any callback (the engine may be waiting
 * for that callback: see WHAT WAITS). A NULL pointer argument is WS_ERR_INVALID_ARGUMENT.
 * A peer is "1202" or "1202@host" or a sip: URI;
 * the host of a peer is ignored: every peer is named by its user at the phone's own domain, so
 * "1202@other.host" is the peer "1202" and a bare user gets the same domain. */

/* Send `utf8` (NUL-terminated, 1 to the Core's limit: E2E_TEXT_MAX bytes over TCP and TLS,
 * over UDP a limit that depends on the names: at least E2E_TEXT_MAX_UDP (192) bytes with short
 * ones, never more than E2E_TEXT_MAX, and less when the request with the account's and the
 * peer's names would pass 1300 bytes) to `to`, encrypted. On
 * WS_OK *out_id is the id of the text; WS_EVENT_E2E_SENT or WS_EVENT_E2E_FAILED, and later
 * WS_EVENT_E2E_DELIVERED, carry it. An empty or too long text, a target that is not a peer:
 * WS_ERR_INVALID_ARGUMENT. WS_ERR_WRONG_STATE while a key change of the peer awaits a decision. */
WsStatus ws_e2e_send_text(WsPhone *phone, const char *to, const char *utf8, uint64_t *out_id);

/* The decision for the identity whose safety number a WS_EVENT_E2E_KEY_CHANGED gave (spaces are
 * ignored). Accept: it is trusted from now on, its held texts are raised and the texts that
 * wait go to it. Reject: its texts are dropped and the identity trusted before stays. A safety
 * number that names no identity awaiting a decision: WS_ERR_INVALID_ARGUMENT. Until the phone
 * has registered (WS_EVENT_REGISTRATION with WS_REG_REGISTERED) both answer
 * WS_ERR_NOT_REGISTERED.
 *
 * After a start from a saved state (e2e_state), every identity that still awaited a decision is
 * raised again as WS_EVENT_E2E_KEY_CHANGED, at every such start, and possibly before the
 * registration event. An app that keeps its own list of pending decisions must not list one
 * twice (same peer and safety_number), and one that cannot decide before the registration has
 * succeeded (for instance when it starts offline) keeps the prompt until then. */
WsStatus ws_e2e_accept_identity(WsPhone *phone, const char *peer, const char *safety_number);
WsStatus ws_e2e_reject_identity(WsPhone *phone, const char *peer, const char *safety_number);

/* The safety number with the identity trusted for `peer`, as a NUL-terminated string of 60
 * digits and 11 spaces: out_len at least 72, else WS_ERR_INVALID_ARGUMENT. A peer with no
 * trusted identity: WS_ERR_INVALID_ARGUMENT. */
WsStatus ws_e2e_safety_number(WsPhone *phone, const char *peer, char *out, size_t out_len);

/* The state now, sealed with the key of the phone's start (pass it as e2e_state next time). To
 * keep the state, use the body of every WS_EVENT_E2E_STATE_CHANGED instead: a state taken here
 * may be newer than the one a text was sent with, but not older. On entry *inout_len is the size of `out`; on WS_OK it is the size written. Too small (or
 * `out` NULL): WS_ERR_INVALID_ARGUMENT and the size needed is written to *inout_len. */
WsStatus ws_e2e_export(WsPhone *phone, uint8_t *out, size_t *inout_len);

#ifdef __cplusplus
}
#endif

#endif /* WISESIP_H */
