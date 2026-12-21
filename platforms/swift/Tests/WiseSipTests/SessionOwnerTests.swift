import AVFoundation
import Foundation
import Testing

@testable import WiseSip

/// The audio session belongs to the process: one `SessionOwner` is shared by every `Phone` and every `Accounts`. These
/// tests run on macOS too: the session is a fake that writes, with the fake devices, into one log, in the order in which
/// things happen. A device is held open in `start` or `stop` by the test, not by a time.

private final class Log: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [String] = []
    func add(_ item: String) { lock.withLock { items.append(item) } }
    var all: [String] { lock.withLock { items } }
    func count(_ item: String) -> Int { all.filter { $0 == item }.count }
    /// Only the session's activations and the devices.
    var order: [String] { all.filter { !$0.hasPrefix("configure") && !$0.hasPrefix("speaker") } }
}

private final class FakeSession: SessionDriving, @unchecked Sendable {
    private struct Refused: Error {}
    private let log: Log
    private let lock = NSLock()
    private var refusals = 0
    private var settingRefusals = 0
    init(_ log: Log) { self.log = log }
    /// The next `count` configurations and speaker switches fail.
    func refuseSettings(_ count: Int) { lock.withLock { settingRefusals = count } }
    private func refusesSetting() -> Bool {
        lock.withLock {
            defer { settingRefusals = max(0, settingRefusals - 1) }
            return settingRefusals > 0
        }
    }
    /// The next `count` activations fail.
    func refuseActivations(_ count: Int) { lock.withLock { refusals = count } }
    func configure(video: Bool) throws {
        if refusesSetting() {
            log.add("refused: \(video ? "video" : "audio")")
            throw Refused()
        }
        log.add("configure \(video ? "video" : "audio")")
    }
    func activate() throws {
        let refused = lock.withLock { () -> Bool in
            defer { refusals = max(0, refusals - 1) }
            return refusals > 0
        }
        log.add(refused ? "activation refused" : "activate")
        if refused { throw Refused() }
    }
    func deactivate() throws { log.add("deactivate") }
    func overrideSpeaker(_ on: Bool) throws {
        if refusesSetting() {
            log.add("refused: speaker \(on)")
            throw Refused()
        }
        log.add("speaker \(on)")
    }
}

private final class Mic: AudioDriving, @unchecked Sendable {
    private struct Refused: Error {}
    private let name: String, log: Log
    private let lock = NSLock()
    private var held = (start: false, stop: false), refuses = false
    init(_ name: String, _ log: Log) { (self.name, self.log) = (name, log) }
    func holdStart(_ on: Bool) { lock.withLock { held.start = on } }
    func holdStop(_ on: Bool) { lock.withLock { held.stop = on } }
    func refuseStarts(_ on: Bool) { lock.withLock { refuses = on } }
    func start(microphone: Bool, into sink: @escaping MicrophoneSink) async throws {
        log.add("\(name) starts")
        while lock.withLock({ held.start }) { try? await Task.sleep(for: .milliseconds(2)) }
        if lock.withLock({ refuses }) {
            log.add("\(name) refused")
            throw Refused()
        }
        log.add("\(name) started")
    }
    func stop() {
        log.add("\(name) stops")
        while lock.withLock({ held.stop }) { Thread.sleep(forTimeInterval: 0.002) }
        log.add("\(name) stopped")
    }
    func play(_ samples: [Int16]) {}
}

@MainActor private func until(_ condition: @MainActor () -> Bool) async {
    for _ in 0..<600 where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
}

/// Long enough for what must not happen to have happened.
private func pause() async { try? await Task.sleep(for: .milliseconds(80)) }

/// Who has the calls and their device: a plain phone, or an `Accounts` with one account.
private enum Kind: String, CaseIterable, Sendable { case phone, accounts }

@MainActor private final class User {
    let core = FakeCore(phoneKey: 101)
    let mic: Mic
    private let name: String, log: Log
    private let account = Phone.Account(user: "A", password: "x", domain: "pbx.test")
    private var phone: Phone?
    private var accounts: Accounts?
    private weak var weakPhone: Phone?
    private weak var weakAccounts: Accounts?

    init(_ kind: Kind, _ name: String, _ log: Log, _ owner: SessionOwner, media: MediaOptions = .automatic) throws {
        (self.name, self.log) = (name, log)
        mic = Mic(name, log)
        let (mic, core) = (mic, core)
        let drivers = MediaDrivers(
            audio: { mic }, camera: { SilentCamera() }, session: owner, notifications: NotificationCenter())
        switch kind {
        case .phone: phone = Phone(core: core, media: media, drivers: drivers)
        case .accounts:
            let made = Accounts(bridge: FakeBridge(), media: media, drivers: drivers) { _ throws(PhoneError) in core }
            try made.add(account)
            accounts = made
        }
        (weakPhone, weakAccounts) = (phone, accounts)
    }

    var calls: [Call] { phone?.calls ?? accounts?.phones.first?.calls ?? [] }
    /// A plain phone's session controller.
    var controller: AudioSessionController? { phone?.media.audioSession }
    var media: MediaController? { phone?.media }

    /// Call `id` becomes active.
    func call(_ id: UInt64 = 1, video: Bool = false) async {
        core.send(.call(.created, .fake(id: id, direction: .incoming, state: .active, video: video)))
        await until { calls.contains { $0.id == id } }
    }

    /// Call `id` rings.
    func ring(_ id: UInt64, video: Bool) async {
        core.send(.call(.created, .fake(id: id, direction: .incoming, state: .incoming, video: video)))
        await until { calls.contains { $0.id == id } }
    }

    /// Call `id` becomes active and its audio runs.
    func talk(_ id: UInt64 = 1, video: Bool = false) async {
        let before = log.count("\(name) started")
        await call(id, video: video)
        await until { log.count("\(name) started") == before + 1 }
        await pause()  // the runner knows it, too
    }

    func hangUp(_ id: UInt64 = 1) async {
        core.send(.call(.ended, .fake(id: id, direction: .incoming, state: .ended, end: .remoteHangup)))
        await until { !calls.contains { $0.id == id } }
    }

    func stop() async {
        await phone?.stop()
        _ = await accounts?.stop()
    }

    func remove() async { await accounts?.remove(account) }

    /// Lets the phone or the accounts go; true when nothing else kept it.
    func release() async -> Bool {
        (phone, accounts) = (nil, nil)
        await until { weakPhone == nil && weakAccounts == nil }
        return weakPhone == nil && weakAccounts == nil
    }
}

/// A phone whose app chooses the speaker when its call is up (on iOS a video call does so by itself).
@MainActor private struct User2 {
    let phone: User
    func talk(video: Bool, speaker: Bool) async {
        await phone.talk(video: video)
        phone.controller?.setSpeaker(speaker)
    }
}

@MainActor @Suite struct SessionOwnerTests {
    private let log = Log()
    private let session: FakeSession
    private let owner: SessionOwner

    init() {
        session = FakeSession(log)
        owner = SessionOwner(session)
    }

    // MARK: The order

    /// The session is active from before the audio starts until after it has stopped.
    @Test(arguments: Kind.allCases)
    fileprivate func theSessionIsDeactivatedOnlyAfterTheAudioHasStopped(kind: Kind) async throws {
        let user = try User(kind, "mic", log, owner)
        user.mic.holdStop(true)
        await user.talk()
        await user.hangUp()
        await until { log.count("mic stops") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops"], "deactivated while the audio stopped")
        user.mic.holdStop(false)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops", "mic stopped", "deactivate"])
    }

    /// A call that ends while its audio is starting: the late start is stopped first.
    @Test(arguments: Kind.allCases, [false, true])
    fileprivate func aCallThatEndsDuringTheStartLeavesTheSessionActiveUntilThatAudioHasStopped(
        kind: Kind, refused: Bool
    ) async throws {
        let user = try User(kind, "mic", log, owner)
        user.mic.holdStart(true)
        user.mic.refuseStarts(refused)
        await user.call()
        await until { log.count("mic starts") == 1 }
        await user.hangUp()
        await pause()
        #expect(log.order == ["activate", "mic starts"], "deactivated while the audio started")
        user.mic.holdStart(false)
        await until { log.count("deactivate") == 1 }
        await pause()
        let end = refused ? ["mic refused", "deactivate"] : ["mic started", "mic stops", "mic stopped", "deactivate"]
        #expect(log.order == ["activate", "mic starts"] + end)
    }

    /// The next call of the same owner comes while the old audio still starts or stops: the session stays active, and is
    /// deactivated once, after the last audio.
    @Test(arguments: Kind.allCases, ["starting", "stopping"])
    fileprivate func theNextCallOfTheSameOwnerCancelsThePendingDeactivation(kind: Kind, old: String) async throws {
        let user = try User(kind, "mic", log, owner)
        if old == "starting" {
            user.mic.holdStart(true)
            await user.call(1)
            await until { log.count("mic starts") == 1 }
        } else {
            user.mic.holdStop(true)
            await user.talk(1)
        }
        await user.hangUp(1)
        await user.call(2)
        await pause()
        user.mic.holdStart(false)
        user.mic.holdStop(false)
        await until { log.count("mic started") == 2 }
        await pause()
        #expect(log.count("deactivate") == 0, "\(log.order)")
        #expect(log.all.last != "deactivate" && log.count("activate") == 2, "\(log.order)")
        await user.hangUp(2)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(Array(log.order.suffix(3)) == ["mic stops", "mic stopped", "deactivate"])
        #expect(log.count("deactivate") == 1)
    }

    // MARK: Two owners

    /// The close of an old call never takes the session from a newer call of another owner.
    @Test(arguments: Kind.allCases, Kind.allCases)
    fileprivate func anOldCloseDoesNotDeactivateTheSessionOfAnotherOwnersCall(old: Kind, new: Kind) async throws {
        let first = try User(old, "old", log, owner), second = try User(new, "new", log, owner)
        first.mic.holdStop(true)
        await first.talk()
        await first.hangUp()
        await until { log.count("old stops") == 1 }
        await second.talk()
        first.mic.holdStop(false)
        await until { log.count("old stopped") == 1 }
        await pause()
        #expect(
            log.order == [
                "activate", "old starts", "old started", "old stops", "activate", "new starts", "new started", "old stopped",
            ])
        await second.hangUp()
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(Array(log.order.suffix(3)) == ["new stops", "new stopped", "deactivate"])
        #expect(log.count("deactivate") == 1)
    }

    /// A newer call works while an old close hangs (its session is activated, its audio runs). When it ends first, the
    /// session stays active until the old audio has stopped, too.
    @Test(arguments: Kind.allCases, Kind.allCases)
    fileprivate func whileACloseHangsANewerCallWorksAndTheLastAudioDeactivates(old: Kind, new: Kind) async throws {
        let first = try User(old, "old", log, owner), second = try User(new, "new", log, owner)
        first.mic.holdStop(true)
        await first.talk()
        await first.hangUp()
        #expect(await first.release())
        await second.talk()
        await second.hangUp()
        await until { log.count("new stopped") == 1 }
        await pause()
        #expect(
            log.order == [
                "activate", "old starts", "old started", "old stops", "activate", "new starts", "new started", "new stops",
                "new stopped",
            ])
        first.mic.holdStop(false)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(Array(log.order.suffix(2)) == ["old stopped", "deactivate"])
        #expect(log.count("deactivate") == 1)
    }

    /// Two calls at once: the first end leaves the session to the other.
    @Test(arguments: Kind.allCases, Kind.allCases)
    fileprivate func theEndOfOneOwnersCallLeavesTheSessionToTheOther(one: Kind, other: Kind) async throws {
        let first = try User(one, "one", log, owner), second = try User(other, "two", log, owner)
        await first.talk()
        await second.talk()
        await first.hangUp()
        await until { log.count("one stopped") == 1 }
        await pause()
        #expect(log.count("deactivate") == 0, "\(log.order)")
        await second.hangUp()
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(Array(log.order.suffix(3)) == ["two stops", "two stopped", "deactivate"])
        #expect(log.count("deactivate") == 1)
    }

    // MARK: An owner that is released

    /// How an owner's call ends before it is released.
    fileprivate enum Way: String, CaseIterable, Sendable {
        case phoneStop, phoneHangUp, phoneDrop, accountsStop, accountsHangUp, accountsRemove, accountsDrop
        var kind: Kind { rawValue.hasPrefix("phone") ? .phone : .accounts }
    }

    private func leave(_ user: User, _ way: Way) async {
        switch way {
        case .phoneStop, .accountsStop: await user.stop()
        case .phoneHangUp, .accountsHangUp: await user.hangUp()
        case .accountsRemove: await user.remove()
        case .phoneDrop, .accountsDrop: break
        }
        #expect(await user.release(), "\(way): something kept the owner")
    }

    /// The owner is released while its audio runs or closes.
    @Test(arguments: Way.allCases)
    fileprivate func anOwnerReleasedWhileItsAudioStopsLeavesNoSessionActive(way: Way) async throws {
        let user = try User(way.kind, "mic", log, owner)
        user.mic.holdStop(true)
        await user.talk()
        await leave(user, way)
        await until { log.count("mic stops") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops"])
        user.mic.holdStop(false)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops", "mic stopped", "deactivate"])
    }

    /// The owner is released while its audio starts.
    @Test(arguments: Way.allCases)
    fileprivate func anOwnerReleasedWhileItsAudioStartsLeavesNoSessionActive(way: Way) async throws {
        let user = try User(way.kind, "mic", log, owner)
        user.mic.holdStart(true)
        await user.call()
        await until { log.count("mic starts") == 1 }
        await leave(user, way)
        await pause()
        #expect(log.order == ["activate", "mic starts"])
        user.mic.holdStart(false)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops", "mic stopped", "deactivate"])
    }

    /// The owner is released when its call is over and its audio has stopped, or has never started.
    @Test(arguments: Way.allCases)
    fileprivate func anOwnerReleasedWhileNoAudioOfItRunsLeavesNoSessionActive(way: Way) async throws {
        let user = try User(way.kind, "mic", log, owner)
        user.mic.refuseStarts(true)
        await user.call()
        await until { log.count("mic refused") == 1 }
        await pause()
        await leave(user, way)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic refused", "deactivate"])
    }

    /// A phone that is dropped in its call gives its use back: the end of a later phone's call deactivates the session.
    @Test(arguments: [false, true])
    func aPhoneDroppedInItsCallDoesNotKeepTheSessionFromTheOthers(callKit: Bool) async throws {
        let dropped = try User(.phone, "left", log, owner), other = try User(.phone, "mic", log, owner)
        if callKit {
            dropped.media?.useExternalAudioSession()
            dropped.media?.audioSessionActive(true)
        }
        await dropped.talk()
        #expect(await dropped.release())
        await until { log.count("left stopped") == 1 }
        await other.talk()
        await other.hangUp()
        await until { log.order.last == "deactivate" }
        await pause()
        #expect(log.count("left stopped") == 1 && log.order.last == "deactivate", "\(log.order)")
    }

    /// A phone with CallKit that is dropped while its camera hangs (which keeps its media controller) gives its use back.
    @Test func aMediaControllerThatOutlivesItsPhoneKeepsNoUse() async throws {
        let dropped = try User(.phone, "left", log, owner), other = try User(.phone, "mic", log, owner)
        dropped.media?.useExternalAudioSession()
        dropped.media?.audioSessionActive(true)
        await dropped.talk()
        let kept = try #require(dropped.media)
        #expect(await dropped.release())
        await until { log.count("left stopped") == 1 }
        await other.talk()
        await other.hangUp()
        await until { log.order.last == "deactivate" }
        #expect(log.count("left stopped") == 1 && log.order.last == "deactivate", "\(log.order)")
        withExtendedLifetime(kept) {}
    }

    /// A phone that is dropped during an interruption has no audio: nothing keeps the session active.
    @Test func aPhoneDroppedDuringAnInterruptionLeavesNoSessionActive() async throws {
        let user = try User(.phone, "mic", log, owner)
        await user.talk()
        user.controller?.interruptionBegan()
        await until { log.count("mic stopped") == 1 }
        #expect(await user.release())
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops", "mic stopped", "deactivate"])
    }

    // MARK: What the session refuses, interrupts and is configured with

    /// The SDK deactivates only what it activated: after its only activation was refused, the session may be the app's.
    @Test(arguments: Kind.allCases, [false, true])
    fileprivate func aRefusedActivationIsFollowedByNoDeactivation(kind: Kind, audioRuns: Bool) async throws {
        let user = try User(kind, "mic", log, owner)
        session.refuseActivations(1)
        user.mic.refuseStarts(!audioRuns)
        await user.call()
        await until { log.count(audioRuns ? "mic started" : "mic refused") == 1 }
        await pause()
        await user.hangUp()
        await pause()
        #expect(log.count("deactivate") == 0, "\(log.order)")
        user.mic.refuseStarts(false)
        await user.talk(2)
        await user.hangUp(2)
        await until { log.count("deactivate") == 1 }
        #expect(log.count("activate") == 1 && log.count("deactivate") == 1, "\(log.order)")
    }

    /// An activation that was refused and succeeds after an interruption is followed by a deactivation.
    @Test func anActivationThatSucceedsAfterAnInterruptionIsFollowedByADeactivation() async throws {
        let user = try User(.phone, "mic", log, owner)
        session.refuseActivations(1)
        await user.talk()
        user.controller?.interruptionBegan()
        user.controller?.interruptionEnded(shouldResume: true)
        await until { log.count("mic started") == 2 }
        await pause()
        await user.hangUp()
        await until { log.count("deactivate") == 1 }
        #expect(log.count("activation refused") == 1 && log.count("activate") == 1 && log.order.last == "deactivate")
    }

    /// The refused activation of one user takes no deactivation from another whose activation succeeded, in either order.
    @Test(arguments: [false, true])
    func aRefusedActivationTakesNoDeactivationFromAnother(refusedEndsFirst: Bool) async throws {
        let refused = try User(.phone, "one", log, owner), good = try User(.accounts, "two", log, owner)
        session.refuseActivations(1)
        await refused.talk()
        await good.talk()
        for user in refusedEndsFirst ? [refused, good] : [good, refused] {
            #expect(log.count("deactivate") == 0)
            await user.hangUp()
            await pause()
        }
        await until { log.count("deactivate") == 1 }
        #expect(log.count("deactivate") == 1 && log.order.last == "deactivate", "\(log.order)")
    }

    // MARK: The settings of the calls that remain

    /// What the session was last told: its kind and where the sound goes.
    private var settings: [String] {
        [log.all.last { $0.hasPrefix("configure") } ?? "", log.all.last { $0.hasPrefix("speaker") } ?? ""]
    }

    /// When a call of another kind ends (or is dropped, or only rang), the session gets back the settings of the newest
    /// active call that remains.
    @Test(arguments: ["ends", "dropped", "rang"], Kind.allCases)
    fileprivate func theSettingsOfTheCallThatRemainsComeBack(how: String, kind: Kind) async throws {
        let other = try User(kind, "other", log, owner)
        let video = User2(phone: try User(.phone, "video", log, owner))
        await video.talk(video: true, speaker: true)
        #expect(settings == ["configure video", "speaker true"])
        if how == "rang" {
            guard kind == .phone else { return }  // an Accounts configures nothing for a call that rings
            await other.ring(1, video: false)
            #expect(settings[0] == "configure audio")
            await other.hangUp()
        } else {
            await other.talk(video: false)
            #expect(settings == ["configure audio", "speaker false"])
            if how == "ends" { await other.hangUp() } else { #expect(await other.release()) }
        }
        await until { settings == ["configure video", "speaker true"] }
        #expect(settings == ["configure video", "speaker true"], "\(how): \(log.all)")
        #expect(log.count("deactivate") == 0)
    }

    /// Two audio calls and a video call; the calls of the same kind change nothing; the app's own choice of the speaker
    /// for a call comes back, too.
    @Test func theNewestRemainingCallDecides() async throws {
        let video = User2(phone: try User(.phone, "one", log, owner))
        let second = try User(.accounts, "two", log, owner), third = try User(.phone, "three", log, owner)
        await video.talk(video: true, speaker: true)
        await second.talk(video: false)
        await third.talk(video: false)
        third.controller?.setSpeaker(true)
        #expect(settings == ["configure audio", "speaker true"])
        let before = log.all.filter { $0.hasPrefix("configure") }.count
        await third.hangUp()
        await until { settings == ["configure audio", "speaker false"] }
        #expect(settings == ["configure audio", "speaker false"], "\(log.all)")
        #expect(log.all.filter { $0.hasPrefix("configure") }.count == before, "the kind did not change")
        await second.hangUp()
        await until { settings == ["configure video", "speaker true"] }
        #expect(settings == ["configure video", "speaker true"], "\(log.all)")
        let all = log.all.filter { $0.hasPrefix("configure") || $0.hasPrefix("speaker") }
        await video.phone.hangUp()
        await until { log.count("deactivate") == 1 }
        #expect(log.all.filter { $0.hasPrefix("configure") || $0.hasPrefix("speaker") } == all, "nothing remains")
    }

    /// A call that only rang leaves the route of a call that does not want the speaker alone (its user may have chosen the
    /// speaker on the system's screen, which the SDK is not told); one that wants the speaker gets it again, because the
    /// return of its kind may have moved the sound.
    @Test(arguments: [false, true])
    func aCallThatOnlyRangLeavesTheRouteOfACallWithoutTheSpeakerAlone(speaker: Bool) async throws {
        let live = User2(phone: try User(.phone, "live", log, owner)), other = try User(.phone, "other", log, owner)
        await live.talk(video: speaker, speaker: speaker)
        let before = log.all.count
        await other.ring(1, video: !speaker)
        await other.hangUp()
        let kinds = speaker ? ["configure audio", "configure video"] : ["configure video", "configure audio"]
        #expect(Array(log.all.dropFirst(before)) == kinds + (speaker ? ["speaker true"] : []))
    }

    /// The speaker changes back when the call that replaced it ends, with and without a change of kind.
    @Test(arguments: [false, true])
    func theSpeakerOfACallThatWantsItOffComesBack(sameKind: Bool) async throws {
        let first = User2(phone: try User(.phone, "one", log, owner))
        let second = User2(phone: try User(.phone, "two", log, owner))
        await first.talk(video: false, speaker: false)
        await second.talk(video: !sameKind, speaker: true)
        #expect(settings[1] == "speaker true")
        await second.phone.hangUp()
        #expect(settings == ["configure audio", "speaker false"], "\(log.all)")
    }

    /// A configuration that the session refused is tried again when the call becomes active.
    @Test func aRefusedConfigurationIsTriedAgainWhenTheCallBecomesActive() async throws {
        let user = try User(.phone, "mic", log, owner)
        session.refuseSettings(1)
        await user.ring(1, video: true)
        #expect(log.all == ["refused: video"])
        user.core.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, video: true, answered: true)))
        await until { log.count("mic started") == 1 }
        #expect(log.all.prefix(3) == ["refused: video", "configure video", "activate"], "\(log.all)")
    }

    /// Settings that the session refused to give back are tried again at the next end.
    @Test func settingsThatWereRefusedAreTriedAgainAtTheNextEnd() async throws {
        let live = User2(phone: try User(.phone, "live", log, owner))
        let other = try User(.phone, "other", log, owner), rings = try User(.phone, "rings", log, owner)
        await live.talk(video: true, speaker: true)
        await rings.ring(1, video: false)
        await other.talk(video: false)
        other.controller?.setSpeaker(false)
        session.refuseSettings(2)
        await other.hangUp()
        #expect(Array(log.all.filter { $0.hasPrefix("refused") }) == ["refused: video", "refused: speaker true"])
        await rings.hangUp()
        #expect(settings == ["configure video", "speaker true"], "\(log.all)")
    }

    /// The same for the speaker alone, with calls of one kind.
    @Test func aSpeakerSwitchThatWasRefusedIsTriedAgainAtTheNextEnd() async throws {
        let live = User2(phone: try User(.phone, "live", log, owner))
        let other = User2(phone: try User(.phone, "other", log, owner)), rings = try User(.phone, "rings", log, owner)
        await live.talk(video: false, speaker: false)
        await rings.ring(1, video: false)
        await other.talk(video: false, speaker: true)
        session.refuseSettings(1)
        await other.phone.hangUp()
        #expect(log.all.last { $0.contains("speaker") } == "refused: speaker false")
        await rings.hangUp()
        #expect(settings == ["configure audio", "speaker false"], "\(log.all)")
    }

    /// A call that changed its kind while it was up gets the new one back.
    @Test func aCallThatChangedItsKindGetsTheNewOneBack() async throws {
        let one = try User(.phone, "one", log, owner), two = try User(.phone, "two", log, owner)
        await one.talk(video: false)
        one.core.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, video: true)))
        await until { settings[0] == "configure video" }
        await two.talk(video: false)
        #expect(settings[0] == "configure audio")
        await two.hangUp()
        #expect(settings[0] == "configure video", "\(log.all)")
    }

    /// A controller that is released without an end leaves neither a use nor its settings.
    @Test func aControllerThatIsReleasedLeavesNothing() async throws {
        let other = try User(.phone, "other", log, owner)
        let runner = MediaController.Runner(start: { true }, stop: {}, started: {}, stopped: {})
        await User2(phone: other).talk(video: true, speaker: true)
        var controller: AudioSessionController? = AudioSessionController(
            owner: owner, notifications: NotificationCenter(), audio: AudioControl(runner))
        controller?.callBecameActive(video: false, speaker: false)
        controller?.systemActivation(true)
        #expect(settings == ["configure audio", "speaker false"])
        controller = nil
        await until { settings == ["configure video", "speaker true"] }
        #expect(settings == ["configure video", "speaker true"], "\(log.all)")
        await other.hangUp()
        await until { log.count("deactivate") == 1 }
        #expect(log.count("deactivate") == 1)
    }

    /// A call that was prepared for its kind, which the settings of another call replaced meanwhile, gets its own when it
    /// becomes active.
    @Test func aCallThatBecomesActiveGetsItsOwnSettingsBack() async throws {
        let one = try User(.phone, "one", log, owner), two = try User(.phone, "two", log, owner)
        await one.ring(1, video: true)
        await two.talk(video: false)
        #expect(settings[0] == "configure audio")
        one.core.send(.call(.answered, .fake(id: 1, direction: .incoming, state: .active, video: true, answered: true)))
        await until { log.count("one started") == 1 }
        #expect(settings[0] == "configure video", "\(log.all)")
    }

    /// A refused activation leaves the call up, is tried again by the next user, and is followed by a deactivation.
    @Test func aRefusedActivationIsTriedAgainByTheNextUser() async throws {
        let first = try User(.phone, "one", log, owner), second = try User(.accounts, "two", log, owner)
        session.refuseActivations(1)
        await first.talk()
        await second.talk()
        await first.hangUp()
        await second.hangUp()
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(
            Array(log.order.prefix(6)) == [
                "activation refused", "one starts", "one started", "activate", "two starts", "two started",
            ])
        #expect(log.order.last == "deactivate" && log.count("deactivate") == 1)
    }

    /// An interruption and a route change stop and start the audio of a call that stays up: the session is not
    /// deactivated, also when the old audio is slow to stop; it is activated again when the interruption ends.
    @Test func anInterruptionAndARouteChangeKeepTheSessionOfTheCall() async throws {
        let user = try User(.phone, "mic", log, owner)
        await user.talk()
        let controller = try #require(user.controller)
        user.mic.holdStop(true)
        controller.interruptionBegan()
        await until { log.count("mic stops") == 1 }
        user.mic.holdStop(false)
        await until { log.count("mic stopped") == 1 }
        await pause()
        #expect(log.count("deactivate") == 0)
        controller.interruptionEnded(shouldResume: true)
        await until { log.count("mic started") == 2 }
        await pause()
        controller.routeChanged()
        await until { log.count("mic started") == 3 }
        await pause()
        let run = ["mic starts", "mic started"], stop = ["mic stops", "mic stopped"]
        #expect(log.order == ["activate"] + run + stop + ["activate"] + run + stop + run)
        await user.hangUp()
        await until { log.count("deactivate") == 1 }
        #expect(Array(log.order.suffix(3)) == stop + ["deactivate"])
        // Nothing follows a call that is over.
        controller.interruptionEnded(shouldResume: true)
        controller.routeChanged()
        controller.setSpeaker(true)
        await pause()
        #expect(log.order.last == "deactivate" && log.count("speaker true") == 0)
    }

    /// Each call is configured for its own kind, also when it is of the kind of the call before and comes while that
    /// one's audio still stops; a call that only rings, too.
    @Test func everyCallIsConfiguredForItsKindAlsoWhileTheOldAudioStops() async throws {
        let user = try User(.phone, "mic", log, owner), other = try User(.phone, "other", log, owner)
        user.mic.holdStop(true)
        await user.talk(1, video: false)
        await user.hangUp(1)
        await other.talk(video: true)
        await user.call(2, video: false)
        #expect(log.all.filter { $0.hasPrefix("configure") } == ["configure audio", "configure video", "configure audio"])
        await user.ring(3, video: true)
        await user.hangUp(2)
        #expect(log.all.filter { $0.hasPrefix("configure") }.last == "configure video", "the call that rings")
        user.mic.holdStop(false)
        await user.hangUp(3)
        await other.hangUp()
        await until { log.count("deactivate") == 1 }
        #expect(log.order.last == "deactivate")
    }

    /// An app that feeds the media itself owns the session: the SDK never touches it.
    @Test(arguments: Kind.allCases)
    fileprivate func theSessionOfAnAppWithCustomMediaIsNotTouched(kind: Kind) async throws {
        let user = try User(kind, "mic", log, owner, media: .custom)
        await user.call(video: true)
        await user.hangUp()
        await user.stop()
        await pause()
        #expect(log.all == [])
    }

    // MARK: CallKit

    /// With CallKit the SDK configures the session and neither activates nor deactivates it, whatever the order of the
    /// call's end and of the system's deactivation.
    @Test(arguments: [false, true])
    func withCallKitTheSdkNeitherActivatesNorDeactivates(systemFirst: Bool) async throws {
        let user = try User(.phone, "mic", log, owner)
        let media = try #require(user.media)
        media.useExternalAudioSession()
        await user.call()
        media.audioSessionActive(true)
        await until { log.count("mic started") == 1 }
        await pause()
        if systemFirst { media.audioSessionActive(false) }
        await user.hangUp()
        if !systemFirst { media.audioSessionActive(false) }
        await until { log.count("mic stopped") == 1 }
        await pause()
        #expect(log.all == ["configure audio", "speaker false", "mic starts", "mic started", "mic stops", "mic stopped"])
    }

    /// CallKit is enabled during a call whose session the SDK activated: the session is CallKit's from then on.
    @Test func callKitEnabledDuringACallTakesTheSessionOver() async throws {
        let user = try User(.phone, "mic", log, owner)
        await user.talk()
        user.media?.useExternalAudioSession()
        await user.hangUp()
        await until { log.count("mic stopped") == 1 }
        await pause()
        #expect(log.order == ["activate", "mic starts", "mic started", "mic stops", "mic stopped"])
    }

    /// Enabling CallKit during a call does not cut the audio that runs.
    @Test func callKitEnabledDuringACallDoesNotCutItsAudio() async throws {
        let user = try User(.phone, "mic", log, owner)
        await user.talk()
        user.media?.useExternalAudioSession()
        await pause()
        #expect(log.count("mic stops") == 0)
    }

    /// A provider is replaced during a call, and the new one activates the session: its use, and the audio of the next
    /// call, outlast that call.
    @Test func theActivationOfASecondProviderOutlastsTheCallOfTheFirst() async throws {
        let kit = try User(.phone, "kit", log, owner), own = try User(.phone, "own", log, owner)
        kit.media?.useExternalAudioSession()
        kit.media?.audioSessionActive(true)
        await kit.talk()
        kit.media?.useExternalAudioSession()
        kit.media?.audioSessionActive(true)
        await kit.hangUp()
        await until { log.count("kit stopped") == 1 }
        await own.talk()
        await own.hangUp()
        await until { log.count("own stopped") == 1 }
        await pause()
        #expect(log.count("deactivate") == 0, "the second provider's use ended with the call")
        await kit.call(2)
        await until { log.count("kit started") == 2 }
        #expect(log.count("kit started") == 2, "the next call has no audio")
    }

    /// A call without CallKit that ends does not take the session that the system has activated for a call with CallKit
    /// (from the system's activation on, before that call is active, too), and the system deactivates it.
    @Test func theEndOfACallWithoutCallKitLeavesTheSystemsSessionAlone() async throws {
        let own = try User(.phone, "own", log, owner), kit = try User(.phone, "kit", log, owner)
        let media = try #require(kit.media)
        media.useExternalAudioSession()
        own.mic.holdStop(true)
        await own.talk()
        await own.hangUp()
        media.audioSessionActive(true)
        own.mic.holdStop(false)
        await until { log.count("own stopped") == 1 }
        await pause()
        await kit.talk()
        media.audioSessionActive(false)
        await until { log.count("kit stopped") == 1 }
        await kit.hangUp()
        await pause()
        #expect(log.count("activate") == 1 && log.count("deactivate") == 0, "\(log.order)")
    }

    /// The audio of a call with CallKit that is slow to stop: a call without CallKit that came and went meanwhile
    /// activated the session, so it is deactivated after the slow audio.
    @Test func whatTheSdkActivatedIsDeactivatedAfterTheSlowAudioOfACallKitCall() async throws {
        let own = try User(.phone, "own", log, owner), kit = try User(.phone, "kit", log, owner)
        let media = try #require(kit.media)
        media.useExternalAudioSession()
        kit.mic.holdStop(true)
        media.audioSessionActive(true)
        await kit.talk()
        await kit.hangUp()
        media.audioSessionActive(false)
        await own.talk()
        await own.hangUp()
        await until { log.count("own stopped") == 1 }
        await pause()
        #expect(log.count("deactivate") == 0, "\(log.order)")
        kit.mic.holdStop(false)
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(Array(log.order.suffix(2)) == ["kit stopped", "deactivate"])
    }

    /// A reset of the provider ends the system's use although no deactivation comes, and the audio with it; the session of
    /// a call without CallKit that is up is left to that call, and what the SDK owes for an earlier one is still done.
    @Test(arguments: ["later call", "call that is up", "earlier call"])
    func aResetOfTheProviderEndsTheSystemsUse(other: String) async throws {
        let own = try User(.phone, "own", log, owner), kit = try User(.phone, "kit", log, owner)
        kit.media?.useExternalAudioSession()
        kit.media?.audioSessionActive(true)
        if other == "earlier call" { await own.talk() }
        await kit.talk()
        if other == "call that is up" { await own.talk() }
        if other == "earlier call" {
            await own.hangUp()
            await until { log.count("own stopped") == 1 }
        }
        kit.media?.systemReset()
        await until { log.count("kit stopped") == 1 }
        #expect(log.count("kit stopped") == 1, "the audio goes on after the reset")
        await kit.hangUp()
        if other == "later call" { await own.talk() }
        await pause()
        if other != "earlier call" {
            #expect(log.count("deactivate") == 0)
            await own.hangUp()
        }
        await until { log.count("deactivate") == 1 }
        #expect(log.count("deactivate") == 1 && log.order.last == "deactivate", "\(log.order)")
    }

    /// The provider shows another phone's calls from now on: what the system does to the session is told to that one, so
    /// the old phone's use ends: at once without a call, else with its call, whose audio is not cut.
    @Test(arguments: [false, true])
    func aProviderThatMovesToAnotherPhoneEndsTheOldPhonesUse(callUp: Bool) async throws {
        let old = try User(.phone, "old", log, owner), new = try User(.phone, "new", log, owner)
        let own = try User(.phone, "own", log, owner)
        let attachment = try #require(old.media?.useExternalAudioSession())
        old.media?.audioSessionActive(true)
        await old.talk()
        if !callUp {
            await old.hangUp()
            await until { log.count("old stopped") == 1 }
        }
        old.media?.systemDetached(attachment)
        new.media?.useExternalAudioSession()
        await own.talk()
        if callUp {
            await own.hangUp()
            await until { log.count("own stopped") == 1 }
            await pause()
            #expect(log.count("old stops") == 0 && log.count("deactivate") == 0, "the old phone's call is still up")
            await old.hangUp()
        } else {
            new.media?.audioSessionActive(false)
            await own.hangUp()
        }
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(log.count("deactivate") == 1 && log.order.last == "deactivate", "\(log.order)")
        // The old phone knows nothing of the session any more: its next call waits for an activation.
        let starts = log.count("old starts")
        await old.call(7)
        await pause()
        #expect(log.count("old starts") == starts)
    }

    /// A second provider for the same phone, whose first one never tells of a deactivation: its use ends too; and the
    /// first one, when it goes, takes nothing from the second.
    @Test func aSecondProviderOfTheSamePhoneEndsTheFirstOnesUseOnly() async throws {
        let kit = try User(.phone, "kit", log, owner), own = try User(.phone, "own", log, owner)
        let first = try #require(kit.media?.useExternalAudioSession())
        kit.media?.audioSessionActive(true)
        let second = try #require(kit.media?.useExternalAudioSession())
        #expect(first != second)
        await own.talk()
        await own.hangUp()
        await until { log.count("deactivate") == 1 }
        #expect(log.count("deactivate") == 1, "the first provider's use did not end")
        kit.media?.audioSessionActive(true)
        kit.media?.systemDetached(first)
        await own.talk(2)
        await own.hangUp(2)
        await until { log.count("own stopped") == 2 }
        await pause()
        #expect(log.count("deactivate") == 1, "the first provider took the second one's use")
        kit.media?.systemDetached(second)
        await until { log.count("deactivate") == 2 }
        #expect(log.count("deactivate") == 2)
    }

    /// A phone with CallKit that is released before the system deactivates its session no longer counts.
    @Test func aReleasedPhoneWithCallKitNoLongerCounts() async throws {
        let own = try User(.phone, "own", log, owner), kit = try User(.phone, "kit", log, owner)
        kit.media?.useExternalAudioSession()  // (nothing here may keep its media: it is released below)
        kit.media?.audioSessionActive(true)
        await kit.talk()
        await kit.hangUp()
        await until { log.count("kit stopped") == 1 }
        await own.talk()
        #expect(await kit.release())
        await own.hangUp()
        await until { log.count("deactivate") == 1 }
        await pause()
        #expect(Array(log.order.suffix(3)) == ["own stops", "own stopped", "deactivate"])
    }
}
