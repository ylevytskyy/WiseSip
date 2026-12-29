namespace WiseSip
{
    /// <summary>The transport of the SIP signalling.</summary>
    public enum Transport
    {
        Udp = 0,
        Tcp = 1,
        /// <summary>SIP over TLS (port 5061 when none is named). The server's certificate and its name are always verified.</summary>
        Tls = 2,
    }

    /// <summary>Whether calls carry encrypted media (SRTP).</summary>
    public enum MediaEncryption
    {
        /// <summary>Plain RTP; a call that takes only encrypted media is refused.</summary>
        Off = 0,
        /// <summary>Encrypted when the far end can, else plain. The server, or a proxy on the way, can make a call plain.</summary>
        Optional = 1,
        /// <summary>Encrypted, or no call.</summary>
        Required = 2,
    }

    /// <summary>How the keys of encrypted media are agreed.</summary>
    public enum KeyExchange
    {
        /// <summary>In the call's signalling (RFC 4568): the servers it passes can read them.</summary>
        Sdes = 0,
        /// <summary>
        /// By a DTLS handshake between the two ends of the media (RFC 5764). Without <see cref="Account.Ice"/>, a server that sends its
        /// side of the handshake only to the address in the call's description, as Asterisk does, does not reach a phone behind NAT.
        /// </summary>
        Dtls = 1,
    }

    /// <summary>How the media of a call finds its way through routers (ICE, RFC 8445), with the servers of <see cref="Account.IceServers"/>.</summary>
    public enum Ice
    {
        /// <summary>Media goes to the address in the far end's call description.</summary>
        Off = 0,
        /// <summary>
        /// The best way that works: direct, through routers, else by a TURN server. A far end without ICE is called as with
        /// <see cref="Off"/>, but with the public address that a server told, if any.
        /// </summary>
        On = 1,
        /// <summary>
        /// By a TURN server only: the call description and the media show the far end no address of the phone (SIP's own headers still
        /// have it). Without a relay there is no call: it ends with <see cref="CallEndKind.Media"/>.
        /// </summary>
        RelayOnly = 2,
    }

    /// <summary>What a server for ICE is and how it is reached.</summary>
    public enum IceServerKind
    {
        /// <summary>Tells the phone its public address, over UDP.</summary>
        Stun = 1,
        /// <summary>Relays media; reached over UDP. Without a <see cref="Stun"/> it tells the public address too.</summary>
        TurnUdp = 2,
        /// <summary>Relays media; reached over TCP, for networks that block UDP.</summary>
        TurnTcp = 3,
        /// <summary>Relays media; reached over TLS. The server's certificate is verified (<see cref="Account.CaFile"/>).</summary>
        TurnTls = 4,
    }

    /// <summary>
    /// A STUN or TURN server. <see cref="Host"/> is an address or a name. <see cref="Port"/>: 0 takes the usual one, 5349 for
    /// <see cref="IceServerKind.TurnTls"/> and 3478 for the others. A TURN server needs <see cref="User"/> and <see cref="Password"/>.
    /// </summary>
    public sealed record IceServer(IceServerKind Kind, string Host, int Port = 0, string User = "", string Password = "")
    {
        /// <summary>Never has the password.</summary>
        public override string ToString() => $"IceServer {{ Kind = {Kind}, Host = {Host}, Port = {Port}, User = {User} }}";
    }

    /// <summary>What the Core knows of the way of a call's audio or video through the network.</summary>
    public enum MediaPath
    {
        /// <summary>Nothing is known to be wrong: there is a way, it is still looked for, or the call goes without ICE.</summary>
        Normal,
        /// <summary>
        /// The far end has not answered for 15 s: what is sent may be lost. After 30 s without an answer the phone stops sending the
        /// stream for good; a call none of whose streams has a way then ends with <see cref="CallEndKind.MediaTimeout"/>.
        /// </summary>
        Interrupted,
        /// <summary>
        /// No way was found in 15 s. The phone looks for about 25 s more, but a call in which nothing is heard ends with
        /// <see cref="CallEndKind.MediaTimeout"/> 30 s after the answer.
        /// </summary>
        Failed,
    }

    /// <summary>Who started a call.</summary>
    public enum CallDirection
    {
        Outgoing = 1,
        Incoming = 2,
    }

    /// <summary>Where a call is in its life. Hold is not a state: see <see cref="Call.IsOnHold"/> and <see cref="Call.IsRemoteOnHold"/>.</summary>
    public enum CallState
    {
        Calling = 1,
        Ringing = 2,
        Incoming = 3,
        Active = 4,
        Ended = 5,
    }

    /// <summary>Why a call is over. <see cref="Unknown"/> is a reason a newer Core reports and this package does not know.</summary>
    public enum CallEndKind
    {
        Unknown = 0,
        LocalHangup = 1,
        RemoteHangup = 2,
        Declined = 3,
        Busy = 4,
        NotFound = 5,
        Rejected = 6,
        NoAnswer = 7,
        Cancelled = 8,
        Missed = 9,
        LocalDeclined = 10,
        Network = 11,
        Media = 12,
        InvalidTarget = 13,
        MediaTimeout = 14,
        SessionExpired = 15,
        NoAck = 16,
        RegistrationLost = 17,
        PhoneStopped = 18,
    }

    /// <summary>Why the Core refused a command. <see cref="Unknown"/> is a refusal this package does not know.</summary>
    public enum PhoneError
    {
        Unknown = 0,
        InvalidArgument = 1,
        Stopped = 2,
        NotRegistered = 3,
        Busy = 4,
        NoSuchCall = 5,
        WrongState = 6,
        Unsupported = 7,
        InCallback = 8,
        Merged = 9,
        NotMerged = 10,
    }

    /// <summary>Where the phone's media comes from.</summary>
    public enum MediaOptions
    {
        /// <summary>The app pushes audio and pictures (<c>Phone.PushAudio</c>, <c>Phone.PushVideo</c>).</summary>
        Custom,
        /// <summary>A 440 Hz tone and a synthetic camera.</summary>
        Synthetic,
        /// <summary>The platform's devices; this package has none, so it is refused when a phone is made.</summary>
        Automatic,
    }

    /// <summary>The state of the phone's registration.</summary>
    public enum RegistrationState
    {
        Registering = 1,
        Registered = 2,
        Failed = 3,
        Lost = 4,
        Stopped = 5,
    }

    /// <summary>
    /// The account a phone registers. <c>Port</c>: 0, the default, takes that of the transport given with it, 5061 for
    /// <see cref="Transport.Tls"/> and 5060 for the others.
    /// </summary>
    public sealed record Account(
        string User,
        string Password,
        string Domain,
        int Port = 0,
        Transport Transport = Transport.Udp,
        string? OutboundProxy = null)
    {
        /// <summary>Every property but the password: an app may log its accounts.</summary>
        public override string ToString() =>
            $"Account {{ User = {User}, Domain = {Domain}, Transport = {Transport}, OutboundProxy = {OutboundProxy}, Port = {Port}, "
            + $"CaFile = {CaFile}, MediaEncryption = {MediaEncryption}, KeyExchange = {KeyExchange}, Ice = {Ice}, "
            + $"IceServers = [{string.Join(", ", IceServers)}], FollowsNetworkChanges = {FollowsNetworkChanges} }}";

        // Properties, not parameters: an app built against the constructor above keeps working.

        /// <summary>
        /// The registrar's port. It stays as it is when a copy (<c>with</c>) or an object initializer names another transport: name the
        /// port there too, or 0, with which the Core takes the default of the transport.
        /// </summary>
        public int Port { get; init; } = Port != 0 ? Port : Transport == Transport.Tls ? 5061 : 5060;

        /// <summary>
        /// For <see cref="Transport.Tls"/> and <see cref="IceServerKind.TurnTls"/>: the path of a PEM file with the certificate(s) of a CA to
        /// trust besides the system's roots (a private CA); null or empty: the system's roots alone. A file that cannot be read fails the
        /// registration of a phone that needs it.
        /// </summary>
        public string? CaFile { get; init; }

        /// <summary>
        /// Whether calls carry encrypted media. That needs <see cref="Transport.Tls"/>: over another transport a phone on an account that
        /// asks for anything but <see cref="MediaEncryption.Off"/> does not start (<see cref="PhoneError.Unsupported"/>).
        /// </summary>
        public MediaEncryption MediaEncryption { get; init; } = MediaEncryption.Off;

        /// <summary>How the media keys are agreed; it counts only when the media is encrypted.</summary>
        public KeyExchange KeyExchange { get; init; } = KeyExchange.Sdes;

        /// <summary>Whether calls use ICE. It works over every <see cref="Transport"/> and with every <see cref="MediaEncryption"/>.</summary>
        public Ice Ice { get; init; } = Ice.Off;

        /// <summary>
        /// The servers for ICE: one <see cref="IceServerKind.Stun"/> at most and any number for TURN, one for each way to reach it. The list
        /// must be right with <see cref="Ice.Off"/> too, but has no effect then. <see cref="Phone.SetIceServers"/> replaces it on a
        /// running phone. Two lists with servers are equal only when they are the same object.
        /// </summary>
        public IReadOnlyList<IceServer> IceServers
        {
            get => _iceServers;
            // One empty list for all: an account without servers equals itself after it was saved and read again. An account that
            // an earlier version saved has none in its text, for which some JSON readers give null.
            init => _iceServers = value is { Count: > 0 } ? value : Array.Empty<IceServer>();
        }

        private readonly IReadOnlyList<IceServer> _iceServers = Array.Empty<IceServer>();

        /// <summary>
        /// Whether the phone goes on when the device moves to another network. Without it a phone that loses its connection to the server
        /// stops. With it the app calls <see cref="Phone.NetworkChanged"/> when there is another network, and a registered phone that
        /// has lost its connection waits 30 s for that. The library does not watch the networks of the device itself.
        /// </summary>
        public bool FollowsNetworkChanges { get; init; }
    }

    /// <summary>The registration as it is now. <see cref="SipStatus"/> is the registrar's refusal, null when there is none.</summary>
    public sealed record Registration(
        RegistrationState State,
        int? SipStatus = null,
        int ExpiresSeconds = 0,
        string Reason = "");

    /// <summary>How a call ended. <see cref="SipStatus"/> is the status that ended it, null when none; <see cref="Report"/> is the Core's report line of an answered call.</summary>
    public sealed record CallEnd(
        CallEndKind Kind,
        int? SipStatus = null,
        string Reason = "",
        string Report = "");

    /// <summary>The counters of an answered call.</summary>
    public sealed record CallStats(
        bool HasVideo,
        TimeSpan Duration,
        ulong AudioRtpSent,
        ulong AudioRtpReceived,
        ulong AudioRtpLost,
        ulong VideoRtpSent,
        ulong VideoRtpReceived,
        ulong VideoFramesEncoded,
        ulong VideoFramesDecoded,
        ulong VideoKeyframesSent,
        ulong VideoPliSent,
        ulong VideoPliReceived,
        ulong VideoBytesSent);

    /// <summary>The Core refused a command.</summary>
    public class PhoneException : Exception
    {
        public PhoneException(PhoneError error, string? message = null) : base(message ?? error.ToString()) => Error = error;

        public PhoneError Error { get; }
    }

    /// <summary>A phone could not register.</summary>
    public class RegistrationException : Exception
    {
        public RegistrationException(Registration registration)
            : base($"The registration {registration.State}" + (registration.SipStatus is { } status ? $" ({status})" : "") + (registration.Reason.Length > 0 ? $": {registration.Reason}" : "")) =>
            Registration = registration;

        public Registration Registration { get; }
    }

    /// <summary>A call ended before it was answered.</summary>
    public class CallFailedException : Exception
    {
        public CallFailedException(CallEnd end)
            : base($"The call ended {end.Kind}" + (end.Reason.Length > 0 ? $": {end.Reason}" : "")) =>
            End = end;

        public CallEnd End { get; }
    }
}
