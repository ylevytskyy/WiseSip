import Foundation

/// The id the phone gave a message when it took it. Ids belong to one phone.
public struct MessageID: Sendable, Hashable {
    public let rawValue: UInt64
}

/// The far end took the message: `status` is the 2xx the server answered.
public struct MessageReceipt: Sendable, Equatable {
    public let id: MessageID
    public let status: Int
}

/// The message did not go, or the far end did not take it. `status` is the refusal the server answered; nil when there was
/// none (a timeout, a lost connection, the phone stopped).
public struct MessageFailure: Error, Sendable, Equatable {
    public let id: MessageID
    public let status: Int?
    public let reason: String
}

/// A message that arrived. The SDK never logs it and keeps none: `description` shows the length of the body only.
public struct IncomingMessage: Sendable, Equatable, CustomStringConvertible, CustomDebugStringConvertible,
    CustomReflectable
{
    /// The sender: a SIP URI for a plain message (`sip:1002@host`), `user@host` for an encrypted text.
    public let from: String
    public let displayName: String?
    /// As the sender wrote it, with its parameters (`text/plain; charset=UTF-8`).
    public let contentType: String
    public let body: Data
    /// The Date header, as it came; nil when there was none.
    public let date: String?
    /// False for a plain message; true for an end-to-end text.
    public let isEncrypted: Bool
    /// End-to-end only: the sender's id of the text.
    public let senderMessageID: MessageID?

    /// The body as UTF-8 when the content type is `text/*` (and the bytes are UTF-8), else nil.
    public var text: String? {
        guard contentType.lowercased().hasPrefix("text/") else { return nil }
        return String(data: body, encoding: .utf8)
    }

    public var description: String {
        "IncomingMessage(from: \(from), contentType: \(contentType), body: \(body.count) bytes, encrypted: \(isEncrypted))"
    }

    public var debugDescription: String { description }

    /// `dump` and the debugger show the length of the body, not its bytes.
    public var customMirror: Mirror {
        Mirror(
            self,
            children: [
                "from": from, "displayName": displayName as Any, "contentType": contentType, "bodyLength": body.count,
                "date": date as Any, "isEncrypted": isEncrypted, "senderMessageID": senderMessageID as Any,
            ])
    }
}

/// What `Phone.messages` tells. `.received` is raised for plain and end-to-end text (`isEncrypted` tells them apart); the other cases belong to end-to-end text only.
public enum MessageEvent: Sendable, Equatable {
    case received(IncomingMessage)
    /// End-to-end: the far end decrypted the text with this id.
    case delivered(MessageID)
    case trusted(peer: String, safetyNumber: String)
    /// End-to-end: the peer's key changed; its texts are held and sending to it throws `.wrongState` until
    /// `acceptIdentity` or `rejectIdentity`. An identity still awaiting a decision is raised again at every start from a
    /// saved state, possibly more than once: match on the safety number, not on the event.
    case keyChanged(peer: String, safetyNumber: String)
    case undecryptable(peer: String)
}

/// Matches the outcomes the Core reports to the calls that wait for them, whichever comes first: an outcome that arrives
/// before its waiter is kept until the waiter asks. When the phone has stopped, every open waiter fails.
final class MessageOutcomes: @unchecked Sendable {
    private enum Slot {
        case early(Result<MessageReceipt, MessageFailure>)
        case waiting(CheckedContinuation<MessageReceipt, any Error>)
        /// The waiter was cancelled; the outcome, when it comes, is dropped.
        case abandoned
    }

    /// The Core counts plain and encrypted ids apart (each starts at 1 on a fresh identity; the encrypted counter is part of
    /// the saved state, so after a restart it goes on from the saved count), so an id names a message only together with its
    /// kind.
    private struct Key: Hashable {
        let id: UInt64
        let encrypted: Bool
    }

    private let lock = NSLock()
    private var slots: [Key: Slot] = [:]
    private var closed = false

    /// An outcome of the Core: it goes to the waiter of its id, or is kept for it.
    func settle(_ id: MessageID, _ result: Result<MessageReceipt, MessageFailure>, encrypted: Bool = false) {
        let key = Key(id: id.rawValue, encrypted: encrypted)
        let waiter: CheckedContinuation<MessageReceipt, any Error>? = lock.withLock {
            switch slots[key] {
            case .waiting(let continuation):
                slots[key] = nil
                return continuation
            case .abandoned:
                slots[key] = nil
                return nil
            case .early: return nil
            case nil:
                slots[key] = .early(result)
                return nil
            }
        }
        waiter?.resume(with: result)
    }

    /// The phone has stopped: every open waiter fails, and so does every later one that has no outcome.
    func close() {
        let open: [(Key, CheckedContinuation<MessageReceipt, any Error>)] = lock.withLock {
            closed = true
            var open: [(Key, CheckedContinuation<MessageReceipt, any Error>)] = []
            for (id, slot) in slots {
                if case .waiting(let continuation) = slot {
                    open.append((id, continuation))
                    slots[id] = nil
                }
            }
            return open
        }
        for (key, continuation) in open { continuation.resume(throwing: Self.stopped(MessageID(rawValue: key.id))) }
    }

    /// True when an outcome for `id` is held for a waiter that has not come yet.
    func holdsOutcome(for id: MessageID, encrypted: Bool = false) -> Bool {
        let key = Key(id: id.rawValue, encrypted: encrypted)
        return lock.withLock {
            if case .early = slots[key] { return true }
            return false
        }
    }

    /// The outcome of `id`; throws `MessageFailure`, or `CancellationError` when the task is cancelled.
    func outcome(of id: MessageID, encrypted: Bool = false) async throws -> MessageReceipt {
        let key = Key(id: id.rawValue, encrypted: encrypted)
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<MessageReceipt, any Error>) in
                let now: Result<MessageReceipt, any Error>? = lock.withLock {
                    if case .early(let result) = slots[key] {
                        slots[key] = nil
                        return result.mapError { $0 }
                    }
                    if closed { return .failure(Self.stopped(id)) }
                    if Task.isCancelled {
                        slots[key] = .abandoned
                        return .failure(CancellationError())
                    }
                    slots[key] = .waiting(continuation)
                    return nil
                }
                if let now { continuation.resume(with: now) }
            }
        } onCancel: {
            let waiter: CheckedContinuation<MessageReceipt, any Error>? = lock.withLock {
                guard case .waiting(let continuation) = slots[key] else { return nil }
                slots[key] = .abandoned
                return continuation
            }
            waiter?.resume(throwing: CancellationError())
        }
    }

    private static func stopped(_ id: MessageID) -> MessageFailure {
        MessageFailure(id: id, status: nil, reason: "the phone stopped")
    }
}
