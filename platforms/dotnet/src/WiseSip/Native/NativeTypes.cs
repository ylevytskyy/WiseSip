using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;

namespace WiseSip
{
    /// <summary>The library or a call into it is not usable as it is (for example, the native library's ABI version is not the one this package was written against).</summary>
    public class WiseSipException : Exception
    {
        public WiseSipException(string message) : base(message) { }
        public WiseSipException(string message, Exception inner) : base(message, inner) { }
    }
}

namespace WiseSip.Native
{
    // The structs and constants of wisesip.h (C ABI version 2), field for field. The field names are the header's, so
    // that AbiTests can compare every size and offset with the C compiler's layout file by name.

    [InlineArray(3)]
    internal struct PlanePointers
    {
        private nint _element0;
    }

    [InlineArray(3)]
    internal struct PlaneStrides
    {
        private nuint _element0;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsRegistration
    {
        public uint struct_size;
        public int state;
        public int sip_status;
        public uint expires_s;
        public byte* reason;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsCallInfo
    {
        public uint struct_size;
        public int direction;
        public ulong id;
        public int state;
        public int video;
        public int held;
        public int remote_held;
        public int answered;
        public int end;
        public int sip_status;
        public int reserved;
        public byte* remote;
        public byte* reason;
        public byte* report;
        public byte* sip_call_id;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsEvent
    {
        public uint struct_size;
        public int kind;
        public int change;
        public int reserved;
        public WsRegistration* registration;
        public WsCallInfo* call;
        // appended for messages; every pointer is valid during the callback only
        public ulong message_id;
        public byte* from;
        public byte* display_name;
        public byte* content_type;
        public byte* body;
        public nuint body_len;
        public byte* date;
        public int message_status;
        public int message_reserved;
        public byte* message_reason;
        // appended for end-to-end text (WS_EVENT_E2E_*); NULL for every other kind
        public byte* safety_number;
        // appended for ICE; the stream of a WS_CHANGE_ICE_*, 0 for every other event
        public int ice_stream;
        public int ice_reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsCallbacks
    {
        public uint struct_size;
        public uint reserved;
        public void* context;
        public delegate* unmanaged<void*, WsEvent*, void> on_event;
        public delegate* unmanaged<void*, ulong, short*, nuint, uint, void> on_audio;
        public delegate* unmanaged<void*, ulong, nint, void> on_video;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsPhoneConfig
    {
        public uint struct_size;
        public int transport;
        public byte* user;
        public byte* password;
        public byte* domain;
        public ushort port;
        public ushort reserved;
        public uint playback_rate;
        public byte* outbound_proxy;
        public byte* ca_file;
        public void* bridge;
        public uint tone_hz;
        public byte* message_types;
        // appended for end-to-end text; NULL e2e_key: E2E off
        public byte* e2e_key;
        public byte* e2e_state;
        public nuint e2e_state_len;
        // appended for encrypted media; 0: off, SDES
        public int media_encryption;
        public int key_exchange;
        // appended for ICE; 0 and no server: off
        public int ice;
        public int ice_reserved;
        public WsIceServer** ice_servers;
        public nuint ice_server_count;
        // appended for a device that changes its network; 0: the phone stops with its connection
        public int network_changes;
        public int network_reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsIceServer
    {
        public uint struct_size;
        public int kind;
        public byte* host;
        public ushort port;
        public ushort reserved;
        public byte* username;
        public byte* password;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct WsBridgeConfig
    {
        public uint struct_size;
        public uint playback_rate;
        public uint tone_hz;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct WsBridgeCallbacks
    {
        public uint struct_size;
        public uint reserved;
        public void* context;
        public delegate* unmanaged<void*, short*, nuint, uint, void> on_audio;
        public delegate* unmanaged<void*, nint, int, void> on_mode;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct WsPicture
    {
        public uint struct_size;
        public int format;
        public uint width;
        public uint height;
        public int rotation;
        public int reserved;
        public PlanePointers planes;
        public PlaneStrides strides;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct WsStats
    {
        public uint struct_size;
        public int has_video;
        public ulong duration_ms;
        public ulong audio_rtp_sent;
        public ulong audio_rtp_received;
        public ulong audio_rtp_lost;
        public ulong video_rtp_sent;
        public ulong video_rtp_received;
        public ulong video_frames_encoded;
        public ulong video_frames_decoded;
        public ulong video_keyframes_sent;
        public ulong video_pli_sent;
        public ulong video_pli_received;
        public ulong video_bytes_sent;
    }

    /// <summary>Every constant of the header.</summary>
    internal static class NativeConstants
    {
        public const uint WS_ABI_VERSION = 2;

        // WsStatus
        public const int WS_OK = 0;
        public const int WS_ERR_INVALID_ARGUMENT = 1;
        public const int WS_ERR_STOPPED = 2;
        public const int WS_ERR_NOT_REGISTERED = 3;
        public const int WS_ERR_BUSY = 4;
        public const int WS_ERR_NO_SUCH_CALL = 5;
        public const int WS_ERR_WRONG_STATE = 6;
        public const int WS_ERR_UNSUPPORTED = 7;
        public const int WS_ERR_IN_CALLBACK = 8;
        public const int WS_ERR_MERGED = 9;
        public const int WS_ERR_NOT_MERGED = 10;

        // WsBridgeCallbacks.on_mode
        public const int WS_LEG_IDLE = 0;
        public const int WS_LEG_HELD = 1;
        public const int WS_LEG_PRIVATE = 2;
        public const int WS_LEG_MERGED = 3;

        // WsPhoneConfig.transport
        public const int WS_TRANSPORT_UDP = 0;
        public const int WS_TRANSPORT_TCP = 1;
        public const int WS_TRANSPORT_TLS = 2;
        public const int WS_MEDIA_ENCRYPTION_OFF = 0;
        public const int WS_MEDIA_ENCRYPTION_OPTIONAL = 1;
        public const int WS_MEDIA_ENCRYPTION_REQUIRED = 2;
        public const int WS_KEY_EXCHANGE_SDES = 0;
        public const int WS_KEY_EXCHANGE_DTLS = 1;
        public const int WS_NETWORK_CHANGES_OFF = 0;
        public const int WS_NETWORK_CHANGES_ON = 1;
        public const int WS_ICE_OFF = 0;
        public const int WS_ICE_ON = 1;
        public const int WS_ICE_RELAY_ONLY = 2;

        // WsIceServer.kind
        public const int WS_ICE_SERVER_STUN = 1;
        public const int WS_ICE_SERVER_TURN_UDP = 2;
        public const int WS_ICE_SERVER_TURN_TCP = 3;
        public const int WS_ICE_SERVER_TURN_TLS = 4;

        // WsRegistration.state
        public const int WS_REG_REGISTERING = 1;
        public const int WS_REG_REGISTERED = 2;
        public const int WS_REG_FAILED = 3;
        public const int WS_REG_LOST = 4;
        public const int WS_REG_STOPPED = 5;

        // WsCallInfo.direction
        public const int WS_OUTGOING = 1;
        public const int WS_INCOMING = 2;

        // WsCallInfo.state
        public const int WS_CALL_CALLING = 1;
        public const int WS_CALL_RINGING = 2;
        public const int WS_CALL_INCOMING = 3;
        public const int WS_CALL_ACTIVE = 4;
        public const int WS_CALL_ENDED = 5;

        // WsCallInfo.end
        public const int WS_END_LOCAL_HANGUP = 1;
        public const int WS_END_REMOTE_HANGUP = 2;
        public const int WS_END_DECLINED = 3;
        public const int WS_END_BUSY = 4;
        public const int WS_END_NOT_FOUND = 5;
        public const int WS_END_REJECTED = 6;
        public const int WS_END_NO_ANSWER = 7;
        public const int WS_END_CANCELLED = 8;
        public const int WS_END_MISSED = 9;
        public const int WS_END_LOCAL_DECLINED = 10;
        public const int WS_END_NETWORK = 11;
        public const int WS_END_MEDIA = 12;
        public const int WS_END_INVALID_TARGET = 13;
        public const int WS_END_MEDIA_TIMEOUT = 14;
        public const int WS_END_SESSION_EXPIRED = 15;
        public const int WS_END_NO_ACK = 16;
        public const int WS_END_REGISTRATION_LOST = 17;
        public const int WS_END_PHONE_STOPPED = 18;

        // WsEvent.kind
        public const int WS_EVENT_REGISTRATION = 1;
        public const int WS_EVENT_CALL = 2;
        public const int WS_EVENT_STOPPED = 3;
        public const int WS_EVENT_MESSAGE_SENT = 4;
        public const int WS_EVENT_MESSAGE_FAILED = 5;
        public const int WS_EVENT_MESSAGE_RECEIVED = 6;
        public const int WS_EVENT_E2E_TEXT = 7;
        public const int WS_EVENT_E2E_SENT = 8;
        public const int WS_EVENT_E2E_DELIVERED = 9;
        public const int WS_EVENT_E2E_FAILED = 10;
        public const int WS_EVENT_E2E_TRUSTED = 11;
        public const int WS_EVENT_E2E_KEY_CHANGED = 12;
        public const int WS_EVENT_E2E_UNDECRYPTABLE = 13;
        public const int WS_EVENT_E2E_STATE_CHANGED = 14;

        // WsEvent.change
        public const int WS_CHANGE_CREATED = 1;
        public const int WS_CHANGE_RINGING = 2;
        public const int WS_CHANGE_ANSWERED = 3;
        public const int WS_CHANGE_HELD = 4;
        public const int WS_CHANGE_RESUMED = 5;
        public const int WS_CHANGE_REMOTE_HELD = 6;
        public const int WS_CHANGE_REMOTE_RESUMED = 7;
        public const int WS_CHANGE_HOLD_FAILED = 8;
        public const int WS_CHANGE_ENDED = 9;
        public const int WS_CHANGE_ICE_INTERRUPTED = 10;
        public const int WS_CHANGE_ICE_FAILED = 11;
        public const int WS_CHANGE_ICE_RESTORED = 12;

        // WsEvent.ice_stream
        public const int WS_STREAM_AUDIO = 1;
        public const int WS_STREAM_VIDEO = 2;

        // WsPicture.format
        public const int WS_PIXEL_I420 = 1;
        public const int WS_PIXEL_NV12 = 2;
        public const int WS_PIXEL_NV21 = 3;
        public const int WS_PIXEL_BGRA = 4;
        public const int WS_PIXEL_RGBA = 5;
    }
}
