import Foundation
import MessengerKit
import Testing

@MainActor @Suite struct AppModelTests {
    @Test func theModelNamesTheDataDirectoryItWasGiven() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("messenger-model-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let model = try AppModel(dataDirectory: directory, secrets: MemorySecrets(), media: .synthetic)
        #expect(model.dataDirectory == directory)
        #expect(model.callCenter.ringing == nil && model.callCenter.active == nil)
        await model.stop()
    }

    /// The views read the container's main context (`.modelContainer`); a text the chat service stores through any other
    /// context never reaches their queries (seen in the screenshots: a received text missing from the open chat).
    @Test func theServicesWriteThroughTheContextTheViewsRead() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("messenger-model-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let model = try AppModel(dataDirectory: directory, secrets: MemorySecrets(), media: .synthetic)
        #expect(model.context === model.container.mainContext)
        await model.stop()
    }
}
