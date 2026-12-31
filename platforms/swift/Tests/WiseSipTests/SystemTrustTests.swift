#if os(iOS)
    import Foundation
    import Testing

    @testable import WiseSip

    private let environment = ProcessInfo.processInfo.environment

    /// Whom a phone on iOS trusts over TLS. Run by scripts/verify-mobile-tls.sh alone (stage ios of verify-sdks.sh leaves
    /// this suite out): it starts a registrar whose certificate comes from a CA of its own, and names it in
    /// WISESIP_PRIVATE_TLS_PORT and WISESIP_PRIVATE_TLS_CA (the CA's PEM file). Needs the internet: the public server is a
    /// web server, so a phone that trusts its certificate gets as far as asking it to register, and no answer.
    @MainActor @Suite struct SystemTrustTests {
        private func account(_ host: String, _ port: UInt16, caFile: String?) -> Phone.Account {
            Phone.Account(
                user: "1001", password: "none", domain: host, port: port, transport: .tls, caFile: caFile)
        }

        private func privateServer(caFile: String?) throws -> Phone.Account {
            let port = try #require(environment["WISESIP_PRIVATE_TLS_PORT"].flatMap(UInt16.init), "no registrar")
            return account("127.0.0.1", port, caFile: caFile)
        }

        /// Why a phone of `account` does not register; nil when it does.
        private func failure(of account: Phone.Account) async throws -> String? {
            do {
                try await Phone.register(account, media: .custom).stop()
                return nil
            } catch let failure as RegistrationFailure {
                return failure.reason
            }
        }

        private func expectTrusted(_ account: Phone.Account) async throws {
            let reason = try #require(try await failure(of: account))
            // Every failure up to the end of the handshake begins so.
            #expect(!reason.hasPrefix("cannot reach the server"), "\(reason)")
        }

        @Test func aServerWithAPublicCertificateIsTrustedWithoutACAFile() async throws {
            try await expectTrusted(account("www.iana.org", 443, caFile: nil))
        }

        @Test func aServerWithAPublicCertificateIsTrustedBesideACAFile() async throws {
            let ca = try #require(environment["WISESIP_PRIVATE_TLS_CA"])
            try await expectTrusted(account("www.iana.org", 443, caFile: ca))
        }

        @Test func aServerWithAPrivateCAIsRefusedWithoutItsCAFile() async throws {
            let reason = try #require(try await failure(of: privateServer(caFile: nil)))
            #expect(reason.contains("unknown issuer"), "\(reason)")
        }

        @Test func aServerWithAPrivateCAIsTrustedWithItsCAFile() async throws {
            let ca = try #require(environment["WISESIP_PRIVATE_TLS_CA"])
            #expect(try await failure(of: privateServer(caFile: ca)) == nil)
        }
    }
#endif
