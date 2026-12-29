/* A phone on the C interface alone, with ICE: an example, and the client of the stages relay-abi, v6only-abi, move-plain
 * and move-dtls-video of scripts/verify-nat.sh.
 *
 *   relay-call call <target> <option>...    calls, and hangs up <duration> seconds after the answer
 *   relay-call listen <option>...           answers one call, for which it waits 10 minutes; the call may last 20
 *
 * The options are named as those of the `wisesip` CLI: --user, --password, --domain, --port, --ice off|on|relay,
 * --stun <host>, --turn <host> with --turn-user and --turn-password, --duration <s>, --audio-source tone:<Hz>,
 * --audio-sink file:<WAV>, and --auto-answer and --max-calls 1, which it always does. One is its own:
 * --password-later: start with a wrong password for the TURN server. A caller's first call then finds no relay; the right
 * password follows on the running phone, as an app does whose passwords expire.
 * For a device that changes its network: --follow-network, and then SIGUSR1 says that there is another one. --transport
 * udp|tcp|tls, --ca-file <PEM>, --dtls (keys by DTLS, required), --video (the synthetic camera), and --then-answer: once the
 * call is over, answer another one.
 *
 * It prints what happens, one line each. Exit 0: a call was answered, and one of the two sides hung up; 2: wrong options. */
#include "wisesip.h"
#include <getopt.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#define RATE 8000

typedef struct {
  atomic_int registered, failed, incoming, answered, ended; /* ended: a WS_END_* */
  atomic_uint_fast64_t call;
  FILE *sound;
  uint32_t bytes;
  double heard;        /* when there was sound last */
  WsCallId first;      /* the call whose sound is kept */
  atomic_int pictures; /* since the last move */
  WsPhone *phone;
} Side;

/* How often SIGUSR1 came, and how often the phone was told. */
static volatile sig_atomic_t networks;
static atomic_int told;
static void another_network(int signal) { (void)signal, networks++; }

static const char *stream(const WsEvent *e) { return e->ice_stream == WS_STREAM_VIDEO ? "video" : "audio"; }

static void on_event(void *context, const WsEvent *e) {
  Side *s = context;
  if (e->kind == WS_EVENT_STOPPED) printf("STOPPED\n");
  if (e->kind == WS_EVENT_REGISTRATION && e->registration->state == WS_REG_REGISTERED) {
    printf("REGISTERED\n");
    s->registered = 1;
  }
  if ((e->registration->state == WS_REG_FAILED || e->registration->state == WS_REG_LOST) && !s->failed) {
    printf("NOT REGISTERED %s\n", e->registration->reason);
    s->failed = 1;
  }
  if (e->kind != WS_EVENT_CALL) return;
  switch (e->change) {
    case WS_CHANGE_CREATED:
      s->call = e->call->id;
      s->incoming = e->call->direction == WS_INCOMING;
      break;
    case WS_CHANGE_ANSWERED: printf("ANSWERED\n"); s->answered = 1; break;
    case WS_CHANGE_ICE_INTERRUPTED: printf("ICE interrupted stream=%s\n", stream(e)); break;
    case WS_CHANGE_ICE_RESTORED: printf("ICE restored stream=%s\n", stream(e)); break;
    case WS_CHANGE_ICE_FAILED: printf("ICE failed stream=%s\n", stream(e)); break;
    case WS_CHANGE_ENDED: printf("ENDED end=%d reason=%s\n", e->call->end, e->call->reason); s->ended = e->call->end; break;
    default: break;
  }
}

static double now(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

static void on_audio(void *context, WsCallId call, const int16_t *samples, size_t count, uint32_t rate) {
  Side *s = context;
  (void)rate; /* RATE, as the configuration says */
  /* Sound after at least 0.1 s without any. */
  double power = 0;
  for (size_t i = 0; i < count; i++) power += (double)samples[i] * samples[i];
  if (power > 1e4 * (double)count) {
    double before = s->heard;
    s->heard = now();
    if (s->heard - before > 0.1) printf("SOUND\n");
  }
  if (!s->first) s->first = call;
  if (call != s->first) return;
  if (s->sound) s->bytes += (uint32_t)(2 * fwrite(samples, 2, count, s->sound));
}

static void on_video(void *context, WsCallId call, const WsFrame *frame) {
  Side *s = context;
  (void)call, (void)frame;
  int n = ++s->pictures;
  if (n == 1 || n % 30 == 0) printf("PICTURES %d\n", n);
}

/* The head of a WAV file of 16-bit mono sound. This is written on little-endian machines, as WAV is. */
static void head(FILE *file, uint32_t bytes) {
  struct { char riff[4]; uint32_t size; char wave[8]; uint32_t sixteen; uint16_t pcm, mono; uint32_t rate, per_second;
           uint16_t block, bits; char data[4]; uint32_t bytes; }
      h = {{'R', 'I', 'F', 'F'}, 36 + bytes, {'W', 'A', 'V', 'E', 'f', 'm', 't', ' '}, 16, 1, 1, RATE, 2 * RATE,
           2, 16, {'d', 'a', 't', 'a'}, bytes};
  rewind(file);
  fwrite(&h, sizeof h, 1, file);
}

/* Waits for `flag`, or for `or_else` to say that it will not come. Tells the phone of another network meanwhile. */
static int within(Side *s, int seconds, atomic_int *flag, atomic_int *or_else) {
  for (int i = 0; i < 100 * seconds && !*flag && !(or_else && *or_else); i++) {
    if (told != networks) {
      told = networks;
      s->pictures = 0;
      printf("ANOTHER NETWORK %s\n", ws_status_text(ws_phone_network_changed(s->phone)));
    }
    usleep(10000);
  }
  return *flag;
}

/* 1 when the call was answered; 0 when it ended before, or could not begin. */
static int dial(WsPhone *phone, Side *s, const char *target, int video) {
  WsCallId call = 0;
  s->ended = 0;
  int status = ws_phone_dial(phone, target, video, &call);
  if (status) return printf("dial: %s\n", ws_status_text(status)), 0;
  if (within(s, 30, &s->answered, &s->ended) || s->ended) return s->answered;
  ws_call_hang_up(phone, call);
  return within(s, 40, &s->ended, NULL), 0;
}

/* 1 when a call came and was answered. */
static int answer(WsPhone *phone, Side *s, int video) {
  s->answered = s->ended = 0;
  printf("LISTENING\n");
  if (!within(s, 600, &s->incoming, &s->failed)) return 0;
  ws_call_answer(phone, s->call, video);
  s->incoming = 0;
  return within(s, 30, &s->answered, &s->ended);
}

/* What the phone does while it runs: calls `target`, or answers one call when that is NULL. With `password`, the TURN server
 * `turn`, one of `config`, gets that one now. 0: the call was answered, and one of the two sides hung up. */
static int run(WsPhone *phone, Side *s, const char *target, int seconds, const WsPhoneConfig *config, WsIceServer *turn,
               const char *password, int video, int then_answer) {
  ws_phone_set_inputs(phone, 1, video); /* the tone, and the synthetic camera */
  if (!within(s, 10, &s->registered, &s->failed)) return printf("no registration\n"), 1;
  if (password) {
    if (target && dial(phone, s, target, video)) return printf("answered with a wrong password\n"), 1;
    turn->password = password;
    int status = ws_phone_set_ice_servers(phone, config->ice_servers, config->ice_server_count);
    printf("NEW SERVERS %s\n", ws_status_text(status));
  }
  if (target) {
    if (!dial(phone, s, target, video)) return 1;
    if (!within(s, seconds, &s->ended, NULL)) ws_call_hang_up(phone, s->call);
  } else if (!answer(phone, s, video)) {
    return 1;
  }
  within(s, target ? 40 : 1200, &s->ended, NULL);
  if (then_answer) {
    if (!answer(phone, s, video)) return 1;
    within(s, 1200, &s->ended, NULL);
  }
  return s->ended != WS_END_LOCAL_HANGUP && s->ended != WS_END_REMOTE_HANGUP;
}

static int usage(void) { return fprintf(stderr, "usage: see the head of relay-call.c\n"), 2; }

/* What stands behind `prefix` in `text`; NULL when it begins otherwise. */
static const char *behind(const char *prefix, const char *text) {
  size_t length = strlen(prefix);
  return strncmp(text, prefix, length) ? NULL : text + length;
}

int main(int argc, char **argv) {
  static const struct option names[] = {
      {"user", 1, 0, 'u'}, {"password", 1, 0, 'p'}, {"domain", 1, 0, 'd'}, {"port", 1, 0, 'P'}, {"ice", 1, 0, 'i'},
      {"stun", 1, 0, 's'}, {"turn", 1, 0, 't'}, {"turn-user", 1, 0, 'U'}, {"turn-password", 1, 0, 'W'},
      {"duration", 1, 0, 'D'}, {"audio-source", 1, 0, 'a'}, {"audio-sink", 1, 0, 'k'}, {"auto-answer", 0, 0, '-'},
      {"max-calls", 1, 0, '-'}, {"password-later", 0, 0, 'l'}, {"follow-network", 0, 0, 'f'},
      {"transport", 1, 0, 'T'}, {"ca-file", 1, 0, 'c'}, {"dtls", 0, 0, 'k' + 256}, {"video", 0, 0, 'v'},
      {"then-answer", 0, 0, 'n'}, {0, 0, 0, 0}};
  WsPhoneConfig config = {.struct_size = sizeof config, .transport = WS_TRANSPORT_UDP, .port = 5060, .playback_rate = RATE};
  WsIceServer stun = {.struct_size = sizeof stun, .kind = WS_ICE_SERVER_STUN};
  WsIceServer turn = {.struct_size = sizeof turn, .kind = WS_ICE_SERVER_TURN_UDP};
  const WsIceServer *servers[2];
  size_t count = 0;
  const char *mode = argc > 1 ? argv[1] : "", *target = NULL, *tone = "440", *sink = NULL;
  int option, seconds = 8, later = 0, video = 0, then_answer = 0, calls = !strcmp(mode, "call");
  Side side = {0};

  setvbuf(stdout, NULL, _IOLBF, 0);
  if (calls && argc > 2) target = argv[2];
  if (calls ? !target : strcmp(mode, "listen") != 0) return usage();
  optind = calls ? 3 : 2;
  while ((option = getopt_long(argc, argv, "", names, NULL)) != -1) switch (option) {
      case 'u': config.user = optarg; break;
      case 'p': config.password = optarg; break;
      case 'd': config.domain = optarg; break;
      case 'P': config.port = (uint16_t)atoi(optarg); break;
      case 'i':
        if (!strcmp(optarg, "relay")) config.ice = WS_ICE_RELAY_ONLY;
        else if (!strcmp(optarg, "on")) config.ice = WS_ICE_ON;
        else if (strcmp(optarg, "off") != 0) return usage();
        break;
      case 's': stun.host = optarg; break;
      case 't': turn.host = optarg; break;
      case 'U': turn.username = optarg; break;
      case 'W': turn.password = optarg; break;
      case 'D': seconds = atoi(optarg); break;
      case 'a': if (!(tone = behind("tone:", optarg))) return usage(); break;
      case 'k': if (!(sink = behind("file:", optarg))) return usage(); break;
      case 'l': later = 1; break;
      case 'f': config.network_changes = WS_NETWORK_CHANGES_ON; break;
      case 'T':
        if (!strcmp(optarg, "tls")) config.transport = WS_TRANSPORT_TLS;
        else if (!strcmp(optarg, "tcp")) config.transport = WS_TRANSPORT_TCP;
        else if (strcmp(optarg, "udp") != 0) return usage();
        break;
      case 'c': config.ca_file = optarg; break;
      case 'k' + 256:
        config.media_encryption = WS_MEDIA_ENCRYPTION_REQUIRED;
        config.key_exchange = WS_KEY_EXCHANGE_DTLS;
        break;
      case 'v': video = 1; break;
      case 'n': then_answer = 1; break;
      case '-': break;
      default: return usage();
    }
  config.tone_hz = (uint32_t)atoi(tone);
  if (stun.host) servers[count++] = &stun;
  if (turn.host) servers[count++] = &turn;
  config.ice_servers = servers;
  config.ice_server_count = count;
  if (sink && !(side.sound = fopen(sink, "wb"))) return perror(sink), 2;
  if (side.sound) head(side.sound, 0);

  const char *password = turn.password;
  if (later) turn.password = "not-the-password";
  WsCallbacks callbacks = {.struct_size = sizeof callbacks, .context = &side, .on_event = on_event, .on_audio = on_audio, .on_video = on_video};
  WsPhone *phone = NULL;
  signal(SIGUSR1, another_network);
  int status = ws_phone_start(&config, &callbacks, &phone);
  if (status) return printf("start: %s\n", ws_status_text(status)), 1;
  side.phone = phone;
  int result = run(phone, &side, target, seconds, &config, &turn, later ? password : NULL, video, then_answer);
  ws_phone_stop(phone); /* always: no callback comes after it, and `side` may go */
  if (side.sound) head(side.sound, side.bytes), fclose(side.sound);
  return result;
}
