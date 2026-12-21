import Foundation
@testable import MessengerKit

/// A scripted `CallControlling`: records what the call centre asked, in order.
@MainActor final class FakeCalls: CallControlling {
    struct Dialed: Equatable { var user: String; var peer: String; var video: Bool }

    var dialed: [Dialed] = []
    var answered: [CallHandleID] = []
    var answeredWithVideo: [Bool] = []
    var hungUp: [CallHandleID] = []
    var released: [CallHandleID] = []
    /// The remote user of each call the fake knows, and the calls with video.
    var peers: [CallHandleID: String] = [:]
    var videos: Set<CallHandleID> = []
    /// The id the next `dial` returns.
    var nextID = CallHandleID("out-1")
    var dialError: Error?
    var answerError: Error?
    /// Runs inside `dial`, before it returns (events that pass the return).
    var onDial: (@MainActor () -> Void)?

    func dial(from user: String, to peer: String, video: Bool) async throws -> CallHandleID {
        if let dialError { throw dialError }
        dialed.append(Dialed(user: user, peer: peer, video: video))
        peers[nextID] = peer
        if video { videos.insert(nextID) }
        onDial?()
        return nextID
    }

    func answer(_ id: CallHandleID, video: Bool) throws {
        if let answerError { throw answerError }
        answered.append(id)
        answeredWithVideo.append(video)
    }

    func hangUp(_ id: CallHandleID) throws { hungUp.append(id) }

    func release(_ id: CallHandleID) { released.append(id) }

    func details(of id: CallHandleID) -> CallDetails? {
        peers[id].map { CallDetails(peer: $0, video: videos.contains(id)) }
    }
}
