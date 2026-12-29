import Testing

@testable import AccountMapping
@testable import WiseSip

/// The twin of `CallMappingTest.kt` for the snapshot of a call (scripts/test-expo-account-mapping.sh).
@Suite @MainActor struct CallMappingTests {
    @Test func aCallIsToldWithTheFieldsItAlwaysHad() {
        let call = Call(
            id: 7, direction: .incoming, remote: "1003", sipCallID: "abc@host", state: .active, hasVideo: true, core: FakeCore())
        var told = callInfo("1001@h", call)
        #expect(told.removeValue(forKey: "audioPath") as? String == "normal")
        #expect(told.removeValue(forKey: "videoPath") as? String == "normal")
        #expect(told as? [String: AnyHashable] == [
            "id": "1001@h/7", "account": "1001@h", "direction": "incoming", "remote": "1003", "sipCallId": "abc@host", "hasVideo": true,
            "isOnHold": false, "isRemoteOnHold": false, "mode": "idle", "state": "active",
        ])
    }

    @Test func theWayOfEachStreamIsTold() {
        let call = Call(id: 7, direction: .outgoing, remote: "1003", state: .active, hasVideo: true, core: FakeCore())
        func told(_ change: CoreCallChange, _ stream: CoreStream) -> [String?] {
            call.pathChanged(change, of: stream)
            let info = callInfo("1001@h", call)
            return [info["audioPath"] as? String, info["videoPath"] as? String]
        }
        #expect(told(.iceInterrupted, .audio) == ["interrupted", "normal"])
        #expect(told(.iceFailed, .video) == ["interrupted", "failed"])
        #expect(told(.iceRestored, .audio) == ["normal", "failed"])
    }
}
