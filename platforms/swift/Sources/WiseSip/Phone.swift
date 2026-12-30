import AVFoundation
import CoreVideo
import Observation

/// Where the media of a phone comes from. `.automatic`: the microphone, the speaker and the camera, started
/// while a call needs them (permission is asked on first use). `.synthetic`: the Core's tone and synthetic
/// camera, and the speaker. `.custom`: the app feeds `pushAudio` and `pushVideo` and takes `onAudio`; no device.
public enum MediaOptions: Sendable { case automatic, synthetic, custom }

/// A phone of one account. Call `stop()` and await it when you are done: it hangs up and unregisters, and returns when
/// the last event is stored. (A phone of an `Accounts` is stopped through it.)
///
/// A phone that is only dropped is cleaned up as far as it can be. At once, nothing its microphone and camera deliver is
/// taken any more and `incomingCalls` ends; its devices then close in the background (one whose start is still under way
/// when that start returns), and its native phone is stopped there (which hangs up and unregisters) once nothing else
/// holds it. A `Call` that the app keeps holds it, and so does a ringing call that nobody has read from a kept
/// `incomingCalls`: the call stays up at the far end, without your microphone and camera (with `.synthetic` media the
/// Core's tone and pictures go on), and the `Call` shows no change any more, until the app lets it go or hangs it up.
/// **So keep the `Phone` for as long as you want its calls, not only a `Call`.**
/// A handler of the app that holds the phone strongly (its own `onAudio`, for example) keeps the phone itself. A drop
/// gives no result and no order with what follows: a process that exits right after it does not unregister the phone, so
/// **await `stop()` before the app exits.**
///
/// The devices of a phone close off the main actor, each on its own executor: `stop()` does not wait for a device that is slow
/// or hangs, nothing it delivers is taken once its closing has begun, and a later start of the same device waits for its
/// close. **While a close hangs, the later calls of this phone are without that device** (no microphone and no speaker,
/// or no camera), and nothing tells you so: the SDK has no event for a device. Other phones have devices of their own,
/// which do not wait for it. (The devices of an `Accounts` behave in the same way, for all of its phones.)
///
/// A command (an unmute, a resume, the switch of the camera; `focus`, `merge` and `split` of an `Accounts`) counts from when the SDK gets a buffer or a picture from
/// the system: what it gets afterwards goes out. Of what it got before, one item of each device that is on its way to
/// the Core just then may still go out, as long as that device keeps running; nothing the device delivered before it was
/// stopped goes out once it has been started again. If the device keeps running while another call begins (a second call
/// of this phone, or a call of any account of an `Accounts`), that one item may reach the new call: the Core drops what
/// is pushed before the new call's media starts, not what the SDK got before that and pushes after it. What the system
/// itself still holds in its own buffers comes after the command. What you push yourself (`pushAudio`, `pushVideo`)
/// counts from the call of that method.
///
/// On iOS all phones and `Accounts` share the app's audio session. It is activated when a call becomes active, and
/// deactivated when no call of any of them needs it and none of their audio is starting, running or closing: a little
/// after the last call's end, and not before a close that hangs has returned, or a start that waits for the user's
/// answer about the microphone. With CallKit the system does both. With `.custom` media the session is yours.
@MainActor @Observable public final class Phone {
    public struct Account: Sendable, Codable, Equatable {
        public var user: String
        public var password: String
        public var domain: String
        public var port: UInt16
        public var transport: Transport
        public var outboundProxy: String?
        /// The path of a PEM file with the certificate(s) of the CAs to trust, for `.tls` and for a `.turnTLS` server. On
        /// iOS the Core does not find the system's roots, so there it trusts this file alone, and with nil no server, not
        /// even one with a public certificate. On macOS the system's roots count too. A file that cannot be read fails the
        /// registration of a phone that needs it.
        public var caFile: String?
        /// Whether calls carry encrypted media (SRTP). Anything but `.off` needs `.tls`: without it the registration fails.
        public var mediaEncryption: MediaEncryption
        /// How the media keys are agreed; it counts only when `mediaEncryption` is not `.off`.
        public var keyExchange: KeyExchange
        /// Whether calls look for a way through routers (ICE). It works over every transport and with every encryption.
        public var ice: ICE
        /// The STUN and TURN servers the phone asks when a call begins; no effect with `.off`. At most one is a `.stun`. Of the
        /// TURN servers the first that gives a relay has the call; those over UDP are asked first. `Phone.setICEServers`
        /// replaces them while the phone runs.
        public var iceServers: [ICEServer]
        /// Whether a call goes on when the device changes its network, as from Wi-Fi to mobile data. The phone then watches
        /// the networks of the device, registers anew from each new one and moves its calls there; without any network it
        /// waits up to 30 s for one. With `false` a phone whose connection is lost stops, and its calls end.
        public var followsNetworkChanges: Bool

        /// `port`: nil takes the default of the transport, 5061 for `.tls` and 5060 for `.udp` and `.tcp`; the stored `port` is
        /// always a number. A port you give is kept as it is, 0 and (for `.tls`) 5060 included: 0 asks the Core for its own
        /// default, 5061 with `.tls`.
        public init(
            user: String, password: String, domain: String, port: UInt16? = nil, transport: Transport = .udp,
            outboundProxy: String? = nil, caFile: String? = nil, mediaEncryption: MediaEncryption = .off,
            keyExchange: KeyExchange = .sdes, ice: ICE = .off, iceServers: [ICEServer] = [],
            followsNetworkChanges: Bool = false
        ) {
            self.user = user
            self.password = password
            self.domain = domain
            self.port = port ?? (transport == .tls ? 5061 : 5060)
            self.transport = transport
            self.outboundProxy = outboundProxy
            self.caFile = caFile
            self.mediaEncryption = mediaEncryption
            self.keyExchange = keyExchange
            self.ice = ice
            self.iceServers = iceServers
            self.followsNetworkChanges = followsNetworkChanges
        }

        /// An account saved before the settings of encryption, ICE or network changes existed has none of them: they are off.
        public init(from decoder: any Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            user = try values.decode(String.self, forKey: .user)
            password = try values.decode(String.self, forKey: .password)
            domain = try values.decode(String.self, forKey: .domain)
            port = try values.decode(UInt16.self, forKey: .port)
            transport = try values.decode(Transport.self, forKey: .transport)
            outboundProxy = try values.decodeIfPresent(String.self, forKey: .outboundProxy)
            caFile = try values.decodeIfPresent(String.self, forKey: .caFile)
            mediaEncryption = try values.decodeIfPresent(MediaEncryption.self, forKey: .mediaEncryption) ?? .off
            keyExchange = try values.decodeIfPresent(KeyExchange.self, forKey: .keyExchange) ?? .sdes
            ice = try values.decodeIfPresent(ICE.self, forKey: .ice) ?? .off
            iceServers = try values.decodeIfPresent([ICEServer].self, forKey: .iceServers) ?? []
            followsNetworkChanges = try values.decodeIfPresent(Bool.self, forKey: .followsNetworkChanges) ?? false
        }
    }

    public enum Transport: Sendable, Codable, Equatable { case udp, tcp, tls }

    /// Whether calls carry encrypted media (SRTP).
    public enum MediaEncryption: String, Sendable, Codable, Equatable, CaseIterable {
        /// Plain RTP; a call that takes only encrypted media is refused.
        case off
        /// Encrypted when the far end can, else plain. The server, or a proxy on the way, can make a call plain.
        case optional
        /// Encrypted, or no call.
        case required
    }

    /// How the keys of encrypted media are agreed.
    public enum KeyExchange: String, Sendable, Codable, Equatable, CaseIterable {
        /// In the call's signalling (RFC 4568): the servers it passes can read them.
        case sdes
        /// By a DTLS handshake between the two ends of the media (RFC 5764). A server that sends its handshake only to the
        /// address in the call description (Asterisk) reaches a phone behind NAT only with `Account.ice`.
        case dtls
    }

    /// Whether calls look for a way through routers (ICE, RFC 8445).
    public enum ICE: String, Sendable, Codable, Equatable, CaseIterable {
        /// Media goes to the address in the far end's call description.
        case off
        /// The best way that works: direct, through routers, else by a TURN server. A far end without ICE is called as with
        /// `.off`, but with the public address that a server told, if any.
        case on
        /// By a TURN server only: the call description and the media show the far end no address of the phone (SIP's own
        /// headers still have it). Without a relay there is no call: it ends with `.media`.
        case relayOnly
    }

    /// A STUN or TURN server.
    public struct ICEServer: Sendable, Codable, Equatable {
        public enum Kind: String, Sendable, Codable, Equatable, CaseIterable {
            /// Tells the phone its public address, over UDP.
            case stun
            /// Relays media; reached over UDP. Without a `.stun` it tells the public address too.
            case turnUDP
            /// Relays media; reached over TCP, for networks that block UDP.
            case turnTCP
            /// Relays media; reached over TLS. The server's certificate is verified; on iOS that needs `Account.caFile`.
            case turnTLS
        }

        public var kind: Kind
        /// An address (IPv6 without brackets) or a name; no port, no "turn:".
        public var host: String
        /// 0: 3478, or 5349 for `.turnTLS`.
        public var port: UInt16
        /// TURN only, where both `user` and `password` are needed. No event, no error and no printed text has the password.
        public var user: String
        public var password: String

        public init(_ kind: Kind, host: String, port: UInt16 = 0, user: String = "", password: String = "") {
            self.kind = kind
            self.host = host
            self.port = port
            self.user = user
            self.password = password
        }
    }

    public enum Registration: Sendable, Equatable {
        case registering, registered(expires: Int), failed(status: Int?, reason: String), lost(reason: String), stopped
    }

    /// The account this phone was made for; nil for a phone on a fake Core.
    public let account: Account?

    /// What the phone tells the `Accounts` it belongs to, on the main actor, after it has stored the change.
    enum Update { case registration(Registration), incoming(Call), call(Call), message(MessageEvent) }
    @ObservationIgnored var onUpdate: ((Update) -> Void)?
    /// Called on the main actor just before a call's ended state is stored, so the `Accounts` can give the call its
    /// last mode before the end can be seen.
    @ObservationIgnored var onEnding: ((Call) -> Void)?
    /// Called on the main actor after `isCameraEnabled` changed, so the `Accounts` can start or stop its one camera.
    @ObservationIgnored var onCameraSwitch: (() -> Void)?
    /// The Bridge's new mode of this phone's leg, on the main actor, in the order of the phone's events.
    @ObservationIgnored var onLegMode: ((LegMode) -> Void)?
    /// Called on the main actor when the Core's phone has been freed (its `stop` returned).
    @ObservationIgnored var onCoreStopped: (() -> Void)?

    public private(set) var registration: Registration = .registering
    public private(set) var calls: [Call] = []

    /// The call that is calling, ringing or active.
    public var activeCall: Call? {
        calls.first { call in
            switch call.state {
            case .calling, .ringing, .active: true
            case .incoming, .ended: false
            }
        }
    }

    /// The call a routing command of the Bridge can mean: the newest active one, else the newest that is not over (the
    /// Core then answers `wrong_state` for it). Calls that have ended are gone from `calls`.
    var currentCall: Call? { newestActiveCall ?? calls.last }

    /// The call the leg's mode belongs to (R3), and the one a routing command means (R9).
    var newestActiveCall: Call? { calls.last { $0.state == .active } }

    /// The `Accounts` that made this phone; stays set after the phone was removed from it.
    @ObservationIgnored weak var owner: Accounts?

    /// `stop` has begun (the app's, or the `Accounts`'): the Core's phone is being, or has been, freed.
    @ObservationIgnored private(set) var stopBegun = false

    /// The call that rings here.
    public var incomingCall: Call? { calls.first { $0.state == .incoming } }

    /// Each incoming call once, when it appears.
    @ObservationIgnored public let incomingCalls: AsyncStream<Call>

    /// What arrives as a message, in order; ends when the phone stops (as `incomingCalls`). A plain message is
    /// `.received` with `isEncrypted == false`. The phone keeps nothing it has handed over, but the stream holds every
    /// event not read yet, without a limit, until the phone stops (received bodies included): an app that does not want
    /// messages still reads it, or makes its phones with `Accounts`. A phone that `Accounts` owns yields nothing here;
    /// its messages are `Accounts.events`.
    @ObservationIgnored public nonisolated let messages: AsyncStream<MessageEvent>

    /// The microphone's samples of the Core's side: the Core's decoded audio, mono 16-bit at 48000 Hz, 20 ms a
    /// buffer, called on a media thread of the Core (it must not wait for anything). Set before the call.
    public nonisolated var onAudio: (@Sendable (AVAudioPCMBuffer) -> Void)? {
        get { router.onAudio }
        set { router.onAudio = newValue }
    }

    public var isMuted: Bool {
        get { mutedState }
        set { if (try? core.setMuted(newValue)) != nil { mutedState = newValue } }
    }

    public var isCameraEnabled: Bool {
        get { cameraEnabledState }
        set {
            guard (try? core.setCameraEnabled(newValue)) != nil else { return }
            cameraEnabledState = newValue
            syncMedia()
            onCameraSwitch?()
        }
    }

    /// Replaces the ICE servers, all of them (the passwords of TURN servers often expire). Calls that begin from now on ask
    /// the new ones; a call that has begun keeps what it got from the old ones. An empty list leaves the phone without a
    /// server. `account` stays as the phone was started, and so does what the app has saved of it. No effect with
    /// `ICE.off`. Throws `.invalidArgument` for a host that is neither an address nor a name and for a TURN server without
    /// a user or password, `.unsupported` for a second `.stun`, `.stopped` after `stop()`; an error changes nothing.
    public func setICEServers(_ servers: [ICEServer]) throws(PhoneError) { try core.setICEServers(servers) }

    /// The session of the running camera, for `LocalPreviewView`; nil when no camera runs.
    package private(set) var cameraSession: AVCaptureSession?

    #if os(iOS)
    /// Sends the sound to the speaker. When a call becomes active it is `true` for a video call and `false` for an
    /// audio call, unless the app set it; set it any time.
    public var isSpeakerOn: Bool {
        get { speakerState }
        set {
            speakerState = newValue
            speakerSetByApp = true
            media.setSpeaker(newValue)
        }
    }
    private var speakerState = false
    /// The app set the speaker since the last call ended: a call that becomes active keeps it.
    private var speakerSetByApp = false
    #endif

    /// The camera that captures during a video call; changing it during a call switches the device. It does nothing for a
    /// phone of an `Accounts`: the camera that all its phones share ignores it (on iOS that is the front camera).
    public var cameraPosition: CameraPosition {
        get { cameraPositionState }
        set {
            cameraPositionState = newValue
            media.setCameraPosition(newValue)
        }
    }
    private var cameraPositionState = CameraPosition.front
    @ObservationIgnored private var liveCallID: UInt64?

    private var mutedState = false
    private var cameraEnabledState = true

    @ObservationIgnored private nonisolated let core: any CoreBridging
    @ObservationIgnored private nonisolated let router = MediaRouter()
    @ObservationIgnored package let media: MediaController
    @ObservationIgnored private let incomingContinuation: AsyncStream<Call>.Continuation
    @ObservationIgnored private let messagesContinuation: AsyncStream<MessageEvent>.Continuation
    @ObservationIgnored nonisolated let messageOutcomes = MessageOutcomes()
    /// The phone was started with an `EndToEnd`.
    @ObservationIgnored private let hasEndToEnd: Bool
    /// `messages` gets the phone's message events. False for a phone that `Accounts` owns: it hands them on as events and
    /// nobody reads `messages`, so the stream would hold every one until the phone stops.
    @ObservationIgnored private let keepsMessages: Bool
    @ObservationIgnored private let registrationWaiters = Waiters()
    @ObservationIgnored private var eventsTask: Task<Void, Never>?

    init(
        core: any CoreBridging, media options: MediaOptions = .custom, drivers: MediaDrivers = .system,
        account: Account? = nil, endToEnd: EndToEnd? = nil, keepsMessages: Bool = true
    ) {
        self.core = core
        self.account = account
        hasEndToEnd = endToEnd != nil
        self.keepsMessages = keepsMessages
        media = MediaController(mode: options, core: core, router: router, drivers: drivers)
        (incomingCalls, incomingContinuation) = AsyncStream.makeStream()
        (messages, messagesContinuation) = AsyncStream.makeStream()
        if options == .synthetic { core.setInputs(audio: .tone, video: .synthetic) }
        let router = router
        core.onVideo = { call, frame in router.video(call: call, frame: frame) }
        core.onAudio = { call, samples, rate in router.audio(call: call, samples: samples, rate: rate) }
        media.onCameraSession = { [weak self] in self?.cameraSession = $0 }
        let inputs = core.inputs
        eventsTask = Task { [weak self] in
            for await input in inputs {
                switch input {
                case .event(let event): self?.handle(event)
                case .mode(let mode): self?.onLegMode?(mode)
                }
            }
            self?.incomingContinuation.finish()
            self?.messagesContinuation.finish()
        }
    }

    deinit {
        // Dropped, with or without `stop`, on any thread (also a Core callback's): nothing its devices deliver is taken from
        // now on; they close from the main actor, each on its own executor. The core, if nothing else holds it, stops the
        // native phone in the background.
        let media = media
        media.ownerGone()
        incomingContinuation.finish()
        messagesContinuation.finish()
        messageOutcomes.close()
        Task { @MainActor in media.close() }
    }

    /// `toneHz` non-zero: the phone sends that tone instead of a microphone. `messageTypes`: the Content-Types of the
    /// messages the phone accepts (parameters are ignored when matching); any other type is refused. Each is `type/subtype`
    /// without a comma, else this throws `.invalidArgument`. An empty list means the Core's default, `text/plain`.
    public convenience init(
        account: Account, media: MediaOptions = .automatic, toneHz: UInt32 = 0, messageTypes: [String] = ["text/plain"],
        endToEnd: EndToEnd? = nil
    ) throws(PhoneError) {
        let config = CoreConfig(account: account, toneHz: toneHz, messageTypes: messageTypes, endToEnd: endToEnd)
        self.init(core: try CoreBridge(config: config, save: endToEnd?.save), media: media, account: account, endToEnd: endToEnd)
    }

    /// A phone that has registered. Throws `RegistrationFailure` when the registration fails. `messageTypes` as for `init`
    /// (an empty list means the Core's default, `text/plain`).
    public static func register(
        _ account: Account, media: MediaOptions = .automatic, messageTypes: [String] = ["text/plain"],
        endToEnd: EndToEnd? = nil
    ) async throws -> Phone {
        try await registered(Phone(account: account, media: media, messageTypes: messageTypes, endToEnd: endToEnd))
    }

    /// `phone` once it has registered; stops it and throws when the registration fails or the task is cancelled.
    static func registered(_ phone: Phone) async throws -> Phone {
        while true {
            let failure: RegistrationFailure
            switch phone.registration {
            case .registered: return phone
            case .registering:
                do {
                    try await phone.registrationWaiters.wait()
                } catch {
                    await phone.stop()
                    throw error
                }
                continue
            case .failed(let status, let reason): failure = RegistrationFailure(status: status, reason: reason)
            case .lost(let reason): failure = RegistrationFailure(status: nil, reason: reason)
            case .stopped: failure = RegistrationFailure(status: nil, reason: "the phone stopped")
            }
            await phone.stop()
            throw failure
        }
    }

    public func startCall(to target: String, video: Bool = true) throws(PhoneError) -> Call {
        let id = try core.dial(target, video: video)
        // The events are read on this actor, so the call's created event has not been seen yet.
        let call = Call(
            id: id, direction: .outgoing, remote: target, state: .calling, hasVideo: video, core: core, account: account)
        call.phone = self
        call.owner = owner
        router.add(call: id, sink: call.videoSink)
        calls.append(call)
        return call
    }

    public func dial(_ target: String, video: Bool = true) async throws -> Call {
        let call = try startCall(to: target, video: video)
        try await call.connected()
        return call
    }

    /// Sends a message (a SIP MESSAGE) and returns when the far end has taken it. Works during a call. Throws
    /// `PhoneError` when the Core refuses it at once (`.invalidArgument` for an empty or too long body, a bad content type,
    /// or a NUL in the target or the content type; `.notRegistered`; `.stopped`), and `MessageFailure` when it was sent and
    /// not taken, or when the phone stops before the answer. Cancelling the task that waits cancels only the wait: the
    /// message goes out all the same and its outcome is dropped. Nothing is logged or kept of the body.
    public func sendMessage(to target: String, contentType: String, body: Data) async throws -> MessageReceipt {
        guard !target.utf8.contains(0), !contentType.utf8.contains(0) else { throw PhoneError.invalidArgument }
        let core = core
        // The Core call runs off the main actor, on a queue of its own.
        let raw: UInt64 = try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global().async {
                continuation.resume(with: Result { try core.sendMessage(target: target, contentType: contentType, body: body) })
            }
        }
        return try await messageOutcomes.outcome(of: MessageID(rawValue: raw))
    }

    /// Sends an end-to-end encrypted text and returns when the PBX has taken it (`.delivered` on `messages` comes when the
    /// far end has decrypted it, and can come before this call returns: keep delivered ids not yet known). Throws
    /// `PhoneError.wrongState` on a phone started without `endToEnd`, and while a key change of the peer awaits the
    /// user's decision (`MessageEvent.keyChanged`; `acceptIdentity` or `rejectIdentity` first); nothing is sent then,
    /// `.invalidArgument` for an empty or too long text, a peer that is not a peer, or a NUL in either (the Core's own limits
    /// are the Core's), `.notRegistered`, `.stopped`; `MessageFailure` when the text did not go, or when the phone stops
    /// before the answer. The Core waits for the app's `save` closure during the call, which runs off the main actor.
    /// Cancelling the task that waits cancels only the wait: the text goes out all the same. Nothing is logged or kept of
    /// the text.
    public func sendMessage(to peer: String, text: String) async throws -> MessageReceipt {
        guard hasEndToEnd else { throw PhoneError.wrongState }
        guard !peer.utf8.contains(0), !text.utf8.contains(0) else { throw PhoneError.invalidArgument }
        let core = core
        let raw: UInt64 = try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global().async {
                continuation.resume(with: Result { try core.e2eSendText(to: peer, text: text) })
            }
        }
        return try await messageOutcomes.outcome(of: MessageID(rawValue: raw), encrypted: true)
    }

    /// Trusts the identity `safetyNumber` names for `peer`, after a `MessageEvent.keyChanged` for it: the texts the Core held
    /// are raised on `messages` and sending to the peer works again. `peer` is as the event gave it (`1002@host`) or the
    /// bare user; spaces in `safetyNumber` do not matter. Throws `PhoneError.invalidArgument` for a safety number that names
    /// no identity awaiting a decision (also one that was decided already). It also throws `.invalidArgument` when the Core
    /// cannot start a session with the accepted key: the decision is spent all the same (held texts are dropped, queued
    /// ones fail), so do not ask the user again for that safety number. `.wrongState` on a phone started without
    /// `endToEnd`, `.notRegistered` until the phone has registered, `.stopped` after `stop()`.
    ///
    /// The Core waits for the app's `save` closure during the call, which therefore runs off the main actor.
    public func acceptIdentity(of peer: String, safetyNumber: String) async throws(PhoneError) {
        try await decide(peer, safetyNumber, accept: true)
    }

    /// Turns the identity `safetyNumber` names for `peer` down: its held texts are dropped and the identity trusted before
    /// stays. Errors and threads as `acceptIdentity(of:safetyNumber:)`.
    public func rejectIdentity(of peer: String, safetyNumber: String) async throws(PhoneError) {
        try await decide(peer, safetyNumber, accept: false)
    }

    private func decide(_ peer: String, _ safetyNumber: String, accept: Bool) async throws(PhoneError) {
        guard hasEndToEnd else { throw .wrongState }
        guard !peer.utf8.contains(0), !safetyNumber.utf8.contains(0) else { throw .invalidArgument }
        let core = core
        let result: Result<Void, PhoneError> = await withCheckedContinuation { continuation in
            DispatchQueue.global().async {
                do throws(PhoneError) {
                    if accept {
                        try core.e2eAccept(peer: peer, safetyNumber: safetyNumber)
                    } else {
                        try core.e2eReject(peer: peer, safetyNumber: safetyNumber)
                    }
                    continuation.resume(returning: .success(()))
                } catch {
                    continuation.resume(returning: .failure(error))
                }
            }
        }
        try result.get()
    }

    /// The safety number (12 groups of 5 digits, 71 characters) of the identity trusted for `peer`, to compare with the
    /// peer's own by voice or in person. Throws `PhoneError.invalidArgument` for a peer with no trusted identity (no
    /// text has been exchanged yet, or the first identity awaits no decision: see `MessageEvent.trusted`), `.wrongState`
    /// on a phone started without `endToEnd`, `.notRegistered`, `.stopped`.
    ///
    /// Synchronous: the Core makes it wait while a state change is being handed to the app's `save` closure, which is safe
    /// on the main actor because `save` must not wait for it. Do not call it from `save` (`.inCallback`).
    public func safetyNumber(for peer: String) throws(PhoneError) -> String {
        guard hasEndToEnd else { throw .wrongState }
        guard !peer.utf8.contains(0) else { throw .invalidArgument }
        return try core.e2eSafetyNumber(for: peer)
    }

    /// The end-to-end state now, sealed with the key of the start: pass it as `EndToEnd.state` of the next start. To keep
    /// the state, save what the `save` closure is given instead; this may be newer, never older. Errors and waiting as
    /// `safetyNumber(for:)`. The blob is the app's: the SDK keeps and logs none of it.
    public func exportEndToEndState() throws(PhoneError) -> Data {
        guard hasEndToEnd else { throw .wrongState }
        return try core.e2eExport()
    }

    /// For tests: the export with a first buffer of `startingCapacity` bytes, so the Core's "too small" answer is exercised.
    func exportEndToEndState(startingCapacity: Int) throws(PhoneError) -> Data {
        guard hasEndToEnd else { throw .wrongState }
        return try core.e2eExport(startingCapacity: startingCapacity)
    }

    /// The Core's phone, for the Bridge's commands.
    nonisolated var legCore: any CoreBridging { core }

    /// Hangs up, unregisters and frees the Core's phone; returns when the last event is stored.
    public func stop() async {
        stopBegun = true
        await core.stop()
        onCoreStopped?()
        await eventsTask?.value
        media.stopAll()
    }

    /// Captured audio for a phone with `.custom`: 16-bit PCM, mono or interleaved stereo, at 8000, 16000, 44100
    /// or 48000 Hz; the Core mixes and resamples it. Callable from any thread. Returns why the Core refused the
    /// buffer, if it did (`.unsupported` for any other format).
    @discardableResult
    public nonisolated func pushAudio(_ buffer: AVAudioPCMBuffer) -> PhoneError? {
        do throws(PhoneError) {
            try core.pushAudio(buffer)
            return nil
        } catch { return error }
    }

    /// One captured picture for a phone with `.custom`: a BGRA or NV12 pixel buffer, and the degrees clockwise
    /// that make it upright (0, 90, 180 or 270). The Core scales it to 640x480 and sends at most 15 a second.
    /// Callable from any thread. Returns why the Core refused it, if it did (`.wrongState` while the camera
    /// is disabled).
    @discardableResult
    public nonisolated func pushVideo(_ pixelBuffer: CVPixelBuffer, rotation: Int) -> PhoneError? {
        do throws(PhoneError) {
            try core.pushVideo(pixelBuffer, rotation: rotation)
            return nil
        } catch { return error }
    }

    // MARK: From the Core

    private func setRegistration(_ next: Registration) {
        // The stop that follows a failure or a loss does not wipe out why it was.
        var next = next
        if next == .stopped {
            switch registration {
            case .failed, .lost: next = registration
            default: break
            }
        }
        if registration != next {
            registration = next
            onUpdate?(.registration(next))
        }
        registrationWaiters.wakeAll()
    }

    private func handle(_ event: CoreEvent) {
        switch event.kind {
        case .registration:
            let raw = event.registration
            switch raw.state {
            case .registering: setRegistration(.registering)
            case .registered: setRegistration(.registered(expires: raw.expires))
            case .failed: setRegistration(.failed(status: raw.sipStatus, reason: raw.reason))
            case .lost: setRegistration(.lost(reason: raw.reason))
            case .stopped: setRegistration(.stopped)
            case .unknown: break  // a state a newer Core reports is never an error: the phone keeps what it showed
            }
        case .stopped:
            setRegistration(.stopped)
            messageOutcomes.close()
        case .call:
            if let info = event.call { handle(info, change: event.change, stream: event.stream) }
        case .messageSent:
            messageOutcomes.settle(
                MessageID(rawValue: event.messageID),
                .success(MessageReceipt(id: MessageID(rawValue: event.messageID), status: event.messageStatus)))
        case .messageFailed:
            let id = MessageID(rawValue: event.messageID)
            messageOutcomes.settle(
                id,
                .failure(
                    MessageFailure(
                        id: id, status: event.messageStatus == 0 ? nil : event.messageStatus,
                        reason: event.messageReason ?? "")))
        case .messageReceived:
            let message = IncomingMessage(
                from: event.from ?? "", displayName: event.displayName, contentType: event.contentType ?? "",
                body: event.body ?? Data(), date: event.date, isEncrypted: false, senderMessageID: nil)
            raise(.received(message))
        case .e2eSent:
            let id = MessageID(rawValue: event.messageID)
            messageOutcomes.settle(id, .success(MessageReceipt(id: id, status: event.messageStatus)), encrypted: true)
        case .e2eFailed:
            let id = MessageID(rawValue: event.messageID)
            messageOutcomes.settle(
                id,
                .failure(
                    MessageFailure(
                        id: id, status: event.messageStatus == 0 ? nil : event.messageStatus,
                        reason: event.messageReason ?? "")),
                encrypted: true)
        case .e2eDelivered:
            raise(.delivered(MessageID(rawValue: event.messageID)))
        case .e2eText:
            let message = IncomingMessage(
                from: event.from ?? "", displayName: event.displayName,
                contentType: event.contentType ?? "text/plain; charset=UTF-8", body: event.body ?? Data(),
                date: event.date, isEncrypted: true, senderMessageID: MessageID(rawValue: event.messageID))
            raise(.received(message))
        case .e2eStateChanged:
            break  // the app's `save` has had it already, inside the Core's callback
        case .e2eTrusted:
            raise(.trusted(peer: event.from ?? "", safetyNumber: event.safetyNumber ?? ""))
        case .e2eKeyChanged:
            raise(.keyChanged(peer: event.from ?? "", safetyNumber: event.safetyNumber ?? ""))
        case .e2eUndecryptable:
            raise(.undecryptable(peer: event.from ?? ""))
        case .unknown:
            break
        }
    }

    private func raise(_ event: MessageEvent) {
        if keepsMessages { messagesContinuation.yield(event) }
        onUpdate?(.message(event))
    }

    /// Tells the media controller which call, if any, is active now.
    private func syncMedia() {
        let live = newestActiveCall
        let pending = live ?? calls.first
        #if os(iOS)
        if live?.id != liveCallID, let live, !speakerSetByApp { speakerState = live.hasVideo }
        if live == nil, liveCallID != nil { speakerSetByApp = false }
        liveCallID = live?.id
        let speaker = speakerState
        #else
        let speaker = false
        #endif
        media.update(
            liveCall: live?.id, video: pending?.hasVideo ?? false, cameraEnabled: cameraEnabledState,
            speaker: speaker, callPending: pending != nil)
    }

    private func handle(_ info: CoreCallInfo, change: CoreCallChange?, stream: CoreStream?) {
        defer { syncMedia() }
        if let call = calls.first(where: { $0.id == info.id }) {
            if info.state == .ended { onEnding?(call) }
            call.apply(info)
            if change == .holdFailed { call.holdFailed() }
            if let change, let stream { call.pathChanged(change, of: stream) }
            if info.state == .ended {
                router.remove(call: info.id)
                calls.removeAll { $0.id == info.id }
            }
            onUpdate?(.call(call))
            return
        }
        // A call this phone does not hold: a new one. A late word about one already over is dropped.
        guard info.state != .ended else { return }
        let call = Call(
            id: info.id, direction: info.direction == .incoming ? .incoming : .outgoing, remote: info.remote,
            state: .calling, hasVideo: info.video, core: core, account: account)
        call.apply(info)
        call.phone = self
        call.owner = owner
        router.add(call: info.id, sink: call.videoSink)
        calls.append(call)
        if call.direction == .incoming { incomingContinuation.yield(call) }
        if call.direction == .incoming { onUpdate?(.incoming(call)) }
        onUpdate?(.call(call))
    }
}

/// Printing an account (`print`, `String(reflecting:)`, `dump`, a failing test's output, an `Accounts.Event`) leaves its
/// password out.
extension Phone.Account: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "Account(user: \(user), domain: \(domain), port: \(port), transport: \(transport), "
            + "outboundProxy: \(outboundProxy ?? "nil"), caFile: \(caFile ?? "nil"), "
            + "mediaEncryption: \(mediaEncryption), keyExchange: \(keyExchange), ice: \(ice), iceServers: \(iceServers), "
            + "followsNetworkChanges: \(followsNetworkChanges))"
    }

    public var debugDescription: String { description }

    public var customMirror: Mirror {
        Mirror(
            self,
            children: [
                "user": user, "domain": domain, "port": port, "transport": transport,
                "outboundProxy": outboundProxy as Any, "caFile": caFile as Any,
                "mediaEncryption": mediaEncryption, "keyExchange": keyExchange, "ice": ice, "iceServers": iceServers,
                "followsNetworkChanges": followsNetworkChanges,
            ],
            displayStyle: .struct)
    }
}

/// The same for a server: its password is left out.
extension Phone.ICEServer: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "ICEServer(kind: \(kind), host: \(host), port: \(port), user: \(user))" }

    public var debugDescription: String { description }

    public var customMirror: Mirror {
        Mirror(self, children: ["kind": kind, "host": host, "port": port, "user": user], displayStyle: .struct)
    }
}
