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
        /// By a DTLS handshake between the two ends of the media (RFC 5764). This SDK has no ICE, so a server that sends its
        /// side of the handshake only to the address in the call's description, as Asterisk does, does not reach a phone behind NAT.
        /// </summary>
        Dtls = 1,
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
            + $"CaFile = {CaFile}, MediaEncryption = {MediaEncryption}, KeyExchange = {KeyExchange} }}";

        // Properties, not parameters: an app built against the constructor above keeps working.

        /// <summary>
        /// The registrar's port. It stays as it is when a copy (<c>with</c>) or an object initializer names another transport: name the
        /// port there too, or 0, with which the Core takes the default of the transport.
        /// </summary>
        public int Port { get; init; } = Port != 0 ? Port : Transport == Transport.Tls ? 5061 : 5060;

        /// <summary>
        /// <see cref="Transport.Tls"/> only: the path of a PEM file with the certificate(s) of a CA to trust besides the system's roots (a
        /// private CA); null or empty: the system's roots alone. A file that cannot be read fails the registration.
        /// </summary>
        public string? CaFile { get; init; }

        /// <summary>
        /// Whether calls carry encrypted media. That needs <see cref="Transport.Tls"/>: over another transport a phone on an account that
        /// asks for anything but <see cref="MediaEncryption.Off"/> does not start (<see cref="PhoneError.Unsupported"/>).
        /// </summary>
        public MediaEncryption MediaEncryption { get; init; } = MediaEncryption.Off;

        /// <summary>How the media keys are agreed; it counts only when the media is encrypted.</summary>
        public KeyExchange KeyExchange { get; init; } = KeyExchange.Sdes;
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
