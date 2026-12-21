import Testing
import WiseSip

@testable import WiseSipDemoKit

@Suite struct CallBoardTests {
    private func row(
        _ key: String, phase: CallPhase = .active, mode: Accounts.Mode = .private
    ) -> CallRow {
        CallRow(
            id: key, accountLabel: key, peer: "1173", direction: .outgoing, phase: phase, mode: mode,
            remoteHeld: false, video: false, answeredAt: nil)
    }

    @Test func rowsKeepFirstSeenOrderAndNilRemoves() {
        var board = CallBoard()
        board.set(row("a@x"), for: "a@x")
        board.set(row("b@x"), for: "b@x")
        board.set(row("a@x", mode: .held), for: "a@x")
        #expect(board.rows.map(\.id) == ["a@x", "b@x"])
        #expect(board.rows[0].mode == .held)
        board.set(nil, for: "a@x")
        #expect(board.rows.map(\.id) == ["b@x"])
        board.set(nil, for: "zzz")
        #expect(board.rows.count == 1)
    }

    @Test func actionTable() {
        var board = CallBoard()
        let cases: [(CallPhase, Accounts.Mode, [CallAction])] = [
            (.incoming, .idle, [.answer, .decline]),
            (.dialing, .idle, [.hangUp]),
            (.ringingOut, .idle, [.hangUp]),
            (.active, .private, [.hold, .hangUp]),
            (.active, .held, [.resume, .hangUp]),
            (.active, .merged, [.split, .hangUp]),
            (.active, .idle, [.hangUp]),
        ]
        for (phase, mode, expected) in cases {
            board.set(row("a@x", phase: phase, mode: mode), for: "a@x")
            #expect(board.actions(for: "a@x") == expected, "\(phase) \(mode)")
        }
        #expect(board.actions(for: "none") == [])
    }

    @Test func mergeAndFocusRules() {
        var board = CallBoard()
        #expect(!board.canMerge && board.focus == nil)
        board.set(row("a@x"), for: "a@x")
        #expect(!board.canMerge)
        #expect(board.mergeable.isEmpty)
        board.set(row("b@x", mode: .held), for: "b@x")
        #expect(board.canMerge)
        #expect(board.mergeable == ["a@x", "b@x"])
        #expect(board.focus?.id == "a@x")  // the private row
        board.set(row("a@x", mode: .held), for: "a@x")
        #expect(board.focus?.id == "a@x")  // none private: the first
        board.set(row("a@x", mode: .merged), for: "a@x")
        board.set(row("b@x", mode: .merged), for: "b@x")
        #expect(!board.canMerge)
        #expect(board.focus?.id == "a@x")  // first merged
        board.set(row("c@x", mode: .private), for: "c@x")
        #expect(board.focus?.id == "c@x")
        board.set(row("b@x", phase: .incoming, mode: .idle), for: "b@x")
        board.set(nil, for: "c@x")
        #expect(board.mergeable == [])  // one active row only
    }
}
