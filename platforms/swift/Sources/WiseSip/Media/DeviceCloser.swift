import Foundation

/// One device's serial executor and the runs of that device: its closes run here, one after another, off the main actor.
/// A run is under way from just before its start until that start has failed or its close has finished.
///
/// What it guarantees: no caller, and not the main actor, waits for a device's `stop()`; a later start of the same device
/// waits for its close; a slow or hung device holds up no other device, as long as the system still has a thread for
/// them. What it does not: the queue has no thread of its own. Each close that hangs keeps one worker thread of the
/// process until it returns, and their number is limited (in one measurement 400 hung closes were harmless; with 520,
/// nothing else that the process had put on a queue or in a task ran until one returned).
final class DeviceExecutor: @unchecked Sendable {
    private let queue = DispatchQueue(label: "org.wisesip.device-close")
    private let lock = NSLock()
    private var runs = 0
    private var afterwards: [@Sendable () -> Void] = []

    /// A run begins: its start is called next. On the main actor, as `whenIdle`: no run begins between its look and its body.
    @MainActor func begin() { lock.withLock { runs += 1 } }

    /// The start of the run failed: there is nothing to close.
    func failed() { ended() }

    /// Runs `body` (the device's stop) on the executor; the run is over when it returns.
    func close(_ body: @escaping @Sendable () -> Void) {
        queue.async { [self] in
            body()
            ended()
        }
    }

    private func ended() {
        let bodies = lock.withLock { () -> [@Sendable () -> Void] in
            runs -= 1
            guard runs == 0 else { return [] }
            defer { afterwards = [] }
            return afterwards
        }
        for body in bodies { body() }
    }

    /// Returns false, without keeping `body`, if no run is under way; otherwise runs it, on any thread, after the last.
    private func after(_ body: @escaping @Sendable () -> Void) -> Bool {
        lock.withLock {
            if runs == 0 { return false }
            afterwards.append(body)
            return true
        }
    }

    /// Returns once no run is under way (at once if none is).
    func waitUntilIdle() async {
        await withCheckedContinuation { (waiter: CheckedContinuation<Void, Never>) in
            if !after({ waiter.resume() }) { waiter.resume() }
        }
    }

    /// Runs `body` once no run is under way: at once if none is.
    @MainActor func whenIdle(_ body: @escaping @MainActor () -> Void) {
        if !after({ Task { @MainActor in body() } }) { body() }
    }
}

/// Whether what a device delivers (the microphone's buffers, the camera's pictures) is taken. It is taken only from the
/// newest run, from when that run's start has succeeded until its closing begins. Everything else is dropped, and nothing
/// is kept for later: between its capture and a later moment the app may have muted, held, switched the camera off or
/// begun another call, and whoever hears or sees it then must not have it (R18). Each run is given a sink of its own,
/// which names the run here, so nothing of an earlier run is ever taken, whenever it arrives.
///
/// The check and the push are one step under one lock, the device's, and a closing and a new run take it too. So once a
/// closing has returned, nothing of that run is on its way, and a callback that stands still in its push never feeds a
/// later run. Whoever closes or begins (the main actor, or the thread that lets the owner go) waits for at most the one
/// push that is under way: it goes to the Core, which converts the item and stores it, waits for nothing that could wait
/// for us, and calls nothing back. Nothing else runs under this lock: no start and no stop of the device, no conversion
/// of ours, and no release that could be the last one of a phone or a core (`MediaController`'s sinks see to that).
///
/// What may still go out: one item that the SDK already had when a command came, or when the Core began another call
/// (neither takes this lock), as long as the run goes on.
final class DeviceGate: @unchecked Sendable {
    private enum State { case closed, starting, open, ownerGone }
    private let lock = NSLock()
    private var state = State.closed
    private var number = 0

    var isOpen: Bool { lock.withLock { state == .open } }

    /// The number of the newest run: during a start, the run that is starting.
    var run: Int { lock.withLock { number } }

    /// A run begins: its start is called next.
    func begin() {
        lock.withLock {
            number += 1
            if state != .ownerGone { state = .starting }
        }
    }

    /// The start of the newest run has succeeded. Does nothing if its closing has begun meanwhile.
    func open() { lock.withLock { if state == .starting { state = .open } } }

    /// From now on nothing is taken.
    func close() { lock.withLock { if state != .ownerGone { state = .closed } } }

    /// The owner of the device has gone: from now on nothing is taken, and no run opens the gate again.
    func ownerGone() { lock.withLock { state = .ownerGone } }

    /// `run` delivered something: runs `take`, which pushes it, if it is taken. The check is made here, after everything
    /// that came before (a conversion, the wait for this lock).
    func pass(_ run: Int, _ take: () -> Void) {
        lock.withLock { if state == .open, run == number { take() } }
    }
}
