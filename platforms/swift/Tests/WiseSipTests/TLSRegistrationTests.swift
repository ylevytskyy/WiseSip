#if os(macOS)
    import Foundation
    import Testing

    @testable import WiseSip

    /// Account 1201 of the Docker PBX over TLS (port 5071). Runs only with WISESIP_PBX_TLS=1 and WISESIP_CA_FILE, the
    /// absolute path of the PBX's generated CA (docker/asterisk/tls/ca.pem of the checkout that started it).
    private let tlsEnvironment = ProcessInfo.processInfo.environment
    private let tlsNote: Comment = "set WISESIP_PBX_TLS=1 and WISESIP_CA_FILE=<root>/docker/asterisk/tls/ca.pem (PBX up)"

    private func pbxAccount(caFile: String) -> Phone.Account {
        Phone.Account(
            user: "1201", password: "test1201", domain: "127.0.0.1", port: 5071, transport: .tls, caFile: caFile)
    }

    /// A CA that did not sign the PBX's certificate, made in a temporary directory; returns its PEM path.
    private func throwawayCA(in directory: URL) throws -> String {
        let key = directory.appendingPathComponent("key.pem").path
        let pem = directory.appendingPathComponent("ca.pem").path
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/openssl")
        process.arguments = [
            "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", pem, "-days", "1", "-subj",
            "/CN=wisesip-throwaway-ca",
        ]
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        process.waitUntilExit()
        #expect(process.terminationStatus == 0)
        return pem
    }

    @MainActor @Suite struct TLSRegistrationTests {
        @Test(.enabled(if: tlsEnvironment["WISESIP_PBX_TLS"] == "1", tlsNote))
        func accountOverTLSRegistersWithThePBXsCA() async throws {
            let ca = try #require(tlsEnvironment["WISESIP_CA_FILE"], "WISESIP_CA_FILE is not set")
            let phone = try await Phone.register(pbxAccount(caFile: ca))
            guard case .registered = phone.registration else {
                Issue.record("registration is \(phone.registration)")
                await phone.stop()
                return
            }
            await phone.stop()
        }

        @Test(.enabled(if: tlsEnvironment["WISESIP_PBX_TLS"] == "1", tlsNote))
        func accountOverTLSWithAnotherCAFailsToRegister() async throws {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            defer { try? FileManager.default.removeItem(at: directory) }
            let wrong = try throwawayCA(in: directory)
            do {
                let phone = try await Phone.register(pbxAccount(caFile: wrong))
                await phone.stop()
                Issue.record("register returned a phone")
            } catch is RegistrationFailure {
            }
        }
    }
#endif
