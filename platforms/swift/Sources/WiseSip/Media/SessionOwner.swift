import Foundation

/// What the SDK does to the audio session. It names no `AVAudioSession` (macOS has none), so that the logic above it runs
/// in the tests of both systems; on iOS `SystemSessionDriver` carries it out.
protocol SessionDriving: AnyObject, Sendable {
    /// Category, mode and options for an audio call or a video call.
    func configure(video: Bool) throws
    func activate() throws
    /// Deactivates the session and tells other apps.
    func deactivate() throws
    /// Routes the output to the speaker (`true`) or leaves it to the session's own choice (`false`).
    func overrideSpeaker(_ on: Bool) throws
}

/// The one owner of the process's audio session: every `Phone` and every `Accounts` uses it, and it outlives them.
///
/// A use lasts from when a call becomes active (with CallKit: from when the system activates the session) until that is
/// over and nothing of the user's audio device is starting, running or closing. The SDK deactivates only what it
/// activated, and only when no use is left, so a close that is late never takes the session from a newer call, and the
/// session outlasts the audio. One use that were never given back would keep the session active for the whole process;
/// each has an end on every path:
/// - The use of a call (`AudioSessionController.callUse`, taken by `callBecameActive`) ends with the user's last active
///   call: its end, `Phone.stop`, `Accounts.stop`, `Accounts.remove`, and the release of a `Phone` or an `Accounts`.
/// - The use of CallKit (`systemUse`, taken by the system's activation) ends with the system's deactivation, a reset of
///   the provider, the release of the phone, and when the provider turns to another phone, is replaced by a second one or
///   is released itself (if a call with that audio is up, when that call ends).
/// - The release of the controller ends whatever it still has.
/// Each of them waits for the audio: for a close that hangs, and for a start that does not return (it may wait for the
/// user's answer about the microphone), because that audio needs the session. Newer calls use the session meanwhile. A
/// runner that is released while its device runs closes it, so no audio runs on without an owner.
///
/// Every call that becomes active activates the session, not only the first: that changes nothing while it is active, and
/// makes good an activation that failed and a deactivation by an interruption or by the app.
///
/// The session has one kind (audio or video) and one speaker switch. Between users (a `Phone`, an `Accounts`) the one whose
/// first active call is the newest decides them, until another user's call needs its own kind; when a user's last active
/// call ends (or a call that only rang), the newest of the users that remain gets its own back. Within one user a call
/// that becomes active beside another changes the kind, but not the speaker: that stays as the user's first active call,
/// or the app, set it.
///
/// What cannot be given back: a route that the user chose on the system's screen (the SDK is not told of it), once
/// another call has changed the speaker, or the change of the kind itself has moved the sound.
@MainActor final class SessionOwner {
    /// What an active call wants of the session.
    struct Settings: Equatable {
        var video: Bool
        var speaker: Bool
    }

    private let session: any SessionDriving
    /// The uses, and whether an activation of each has succeeded.
    private var uses: [Int: Bool] = [:]
    /// The active calls' settings, the newest last.
    private var calls: [(id: Int, settings: Settings)] = []
    private var lastID = 0
    /// A use that activated the session has ended since the session was last deactivated.
    private var mustDeactivate = false
    /// What the session was last told (nil: nothing, or it refused).
    private(set) var isVideo: Bool?
    private var isSpeaker: Bool?

    nonisolated init(_ session: any SessionDriving) { self.session = session }

    // MARK: Uses

    /// A use begins. A refused activation leaves it a use (the call stays up and its audio is started).
    func begin(activating: Bool) -> Int {
        lastID += 1
        uses[lastID] = false
        if activating { activate(for: lastID) }
        return lastID
    }

    /// Activates the session (again) for `use`.
    func activate(for use: Int) {
        if (try? session.activate()) != nil, uses[use] != nil { uses[use] = true }
    }

    /// `use` is over, with its audio. `deactivating`: the SDK, not CallKit, is to deactivate the session for it; nothing
    /// is to be deactivated for a use whose activation was refused (the session may be the app's).
    func end(_ use: Int, deactivating: Bool) {
        if uses.removeValue(forKey: use) == true, deactivating { mustDeactivate = true }
        guard uses.isEmpty, mustDeactivate else { return }
        mustDeactivate = false
        try? session.deactivate()
    }

    /// CallKit has deactivated the session.
    func systemDeactivated() { mustDeactivate = false }

    // MARK: Settings

    func configure(video: Bool) {
        isVideo = (try? session.configure(video: video)) == nil ? nil : video
    }

    private func overrideSpeaker(_ on: Bool) {
        isSpeaker = (try? session.overrideSpeaker(on)) == nil ? nil : on
    }

    /// A call became active (the session is configured for its kind, and active): it decides from now on.
    func callStarted(_ settings: Settings) -> Int {
        lastID += 1
        calls.append((lastID, settings))
        overrideSpeaker(settings.speaker)
        return lastID
    }

    /// The kind of an active call has changed (and the session is configured for it).
    func change(_ call: Int, video: Bool) {
        if let index = calls.firstIndex(where: { $0.id == call }) { calls[index].settings.video = video }
    }

    /// The app chose the speaker during a call: at once, and for this call later.
    func change(_ call: Int, speaker: Bool) {
        if let index = calls.firstIndex(where: { $0.id == call }) { calls[index].settings.speaker = speaker }
        overrideSpeaker(speaker)
    }

    /// A call has ended (nil: one that was never active): the newest that remains gets its settings back.
    func callEnded(_ call: Int?) {
        calls.removeAll { $0.id == call }
        guard let now = calls.last?.settings else { return }
        let newKind = isVideo != now.video
        if newKind { configure(video: now.video) }
        // A new kind may have moved the sound away from the speaker, so a call that wants it gets it again. A call that
        // does not is left alone if the SDK has not changed the speaker since: its user may have chosen a route.
        if isSpeaker != now.speaker || (newKind && now.speaker) { overrideSpeaker(now.speaker) }
    }
}
