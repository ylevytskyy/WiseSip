import Foundation
import Testing
import WiseSip
import WiseSipDemoKit

private func makeIsolatedDefaults() -> (UserDefaults, String) {
    let suite = "WiseSipDemoKitTests.AccountStore.\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defaults.removePersistentDomain(forName: suite)
    return (defaults, suite)
}

@Suite struct AccountStoreTests {
    @Test func savingValidDraftPersistsProfileNormalizesBlankProxyAndIsolatesPassword() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let secrets = InMemorySecretStore()
        let store = AccountStore(defaults: defaults, secrets: secrets)

        let draft = AccountDraft(
            label: "  Office Desk  ",
            user: "1001",
            password: "s3cr3t-password",
            domain: "pbx.example.com",
            portText: "5070",
            transport: .tcp,
            outboundProxyText: "   \t  ",
            register: true
        )

        let saved = try store.save(draft)

        #expect(saved.label == "Office Desk")
        #expect(saved.displayName == "Office Desk")
        #expect(saved.user == "1001")
        #expect(saved.domain == "pbx.example.com")
        #expect(saved.port == 5070)
        #expect(saved.transport == .tcp)
        #expect(saved.outboundProxy == nil)
        #expect(saved.register == true)

        #expect(store.profiles == [saved])

        // Password is stored in SecretStore under UUID, never in UserDefaults.
        #expect(try store.password(for: saved.id) == "s3cr3t-password")
        #expect(secrets.allSecrets == [saved.id.uuidString: "s3cr3t-password"])

        let persistedValues = defaults.persistentDomain(forName: suite) ?? [:]
        for (_, value) in persistedValues {
            if let data = value as? Data, let text = String(data: data, encoding: .utf8) {
                #expect(!text.contains("s3cr3t-password"))
            } else if let text = value as? String {
                #expect(!text.contains("s3cr3t-password"))
            }
        }

        // Phone.Account conversion matches profile fields and password.
        let phoneAccount = saved.makePhoneAccount(password: "s3cr3t-password")
        #expect(
            phoneAccount
                == Phone.Account(
                    user: "1001",
                    password: "s3cr3t-password",
                    domain: "pbx.example.com",
                    port: 5070,
                    transport: .tcp,
                    outboundProxy: nil
                ))
    }

    @Test func displayNameFallsBackToUserAtDomainAndTrimsOutboundProxy() throws {
        let draft = AccountDraft(
            label: "   ",
            user: " 1002 ",
            password: "pw",
            domain: " sip.local ",
            portText: " 5060 ",
            transport: .udp,
            outboundProxyText: "  proxy.local:5061  ",
            register: false
        )
        let (profile, password) = try draft.validate().get()
        #expect(profile.displayName == "1002@sip.local")
        #expect(profile.user == "1002")
        #expect(profile.domain == "sip.local")
        #expect(profile.outboundProxy == "proxy.local:5061")
        #expect(password == "pw")
    }

    @Test func validationRejectsBlankUserDomainAndBadPorts() {
        let allInvalid = AccountDraft(user: "   ", domain: "", portText: "0")
        #expect(throws: AccountValidationFailure(errors: [.emptyUser, .emptyDomain, .invalidPort])) {
            _ = try allInvalid.validate().get()
        }

        #expect(throws: AccountValidationFailure(errors: [.invalidPort])) {
            _ = try AccountDraft(user: "1001", domain: "pbx.local", portText: "70000").validate().get()
        }
        #expect(throws: AccountValidationFailure(errors: [.invalidPort])) {
            _ = try AccountDraft(user: "1001", domain: "pbx.local", portText: "abc").validate().get()
        }
        #expect(throws: AccountValidationFailure(errors: [.invalidPort])) {
            _ = try AccountDraft(user: "1001", domain: "pbx.local", portText: "").validate().get()
        }
    }

    @Test func savingInvalidDraftThrowsAndLeavesStoreUnchanged() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let secrets = InMemorySecretStore()
        let store = AccountStore(defaults: defaults, secrets: secrets)

        let existing = try store.save(
            AccountDraft(user: "1001", password: "pw1", domain: "pbx.local", portText: "5060")
        )

        #expect(throws: AccountValidationFailure(errors: [.emptyUser, .invalidPort])) {
            try store.save(AccountDraft(user: " ", password: "pw2", domain: "pbx.local", portText: "0"))
        }

        #expect(store.profiles == [existing])
        #expect(secrets.allSecrets == [existing.id.uuidString: "pw1"])
    }

    @Test func updatingExistingProfileReplacesInPlaceAndPersistsAcrossReload() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let secrets = InMemorySecretStore()
        let store = AccountStore(defaults: defaults, secrets: secrets)

        let first = try store.save(
            AccountDraft(label: "First", user: "1001", password: "pw1", domain: "pbx.local", portText: "5060")
        )
        let second = try store.save(
            AccountDraft(label: "Second", user: "1002", password: "pw2", domain: "pbx.local", portText: "5060")
        )

        var edit = AccountDraft(profile: first, password: "pw1-updated")
        edit.label = "Primary"
        edit.outboundProxyText = "proxy.local:5061"
        edit.transport = .tcp
        let updated = try store.save(edit)

        #expect(updated.id == first.id)
        #expect(store.profiles == [updated, second])
        #expect(try store.password(for: first.id) == "pw1-updated")

        // Fresh store reloads persisted profiles.
        let reloaded = AccountStore(defaults: defaults, secrets: secrets)
        #expect(reloaded.profiles == [updated, second])
        #expect(try reloaded.password(for: first.id) == "pw1-updated")
        #expect(try reloaded.password(for: second.id) == "pw2")
    }

    @Test func deletingProfileRemovesItsSecretAndLeavesTheOthersAlone() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let secrets = InMemorySecretStore()
        let store = AccountStore(defaults: defaults, secrets: secrets)

        let first = try store.save(
            AccountDraft(user: "1001", password: "pw1", domain: "pbx.local", portText: "5060")
        )
        let second = try store.save(
            AccountDraft(user: "1002", password: "pw2", domain: "pbx.local", portText: "5060")
        )

        store.setRegister(true, id: second.id)

        try store.delete(id: first.id)
        #expect(store.profiles.map(\.id) == [second.id])
        #expect(store.isSwitchedOn(id: second.id))
        #expect(try store.password(for: first.id) == nil)
        #expect(secrets.allSecrets == [second.id.uuidString: "pw2"])

        try store.delete(id: second.id)
        #expect(store.profiles.isEmpty)
        #expect(store.switchedOn.isEmpty)
        #expect(secrets.allSecrets.isEmpty)

        // Reloading after deleting all profiles stays empty.
        let reloaded = AccountStore(defaults: defaults, secrets: secrets)
        #expect(reloaded.profiles.isEmpty)
    }

    @Test func legacyAccountMigratesOnceIntoSingleProfileAndUuidSecret() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }

        defaults.set("1003", forKey: "user")
        defaults.set("127.0.0.1", forKey: "server")
        defaults.set(5080, forKey: "port")
        defaults.set(true, forKey: "tcp")
        let secrets = InMemorySecretStore(["1003": "legacy-secret"])

        let firstStore = AccountStore(defaults: defaults, secrets: secrets)
        #expect(firstStore.profiles.count == 1)
        let migrated = try #require(firstStore.profiles.first)
        #expect(migrated.user == "1003")
        #expect(migrated.domain == "127.0.0.1")
        #expect(migrated.port == 5080)
        #expect(migrated.transport == .tcp)
        #expect(migrated.outboundProxy == nil)
        #expect(migrated.register == false)
        #expect(try firstStore.password(for: migrated.id) == "legacy-secret")

        // Calling migrateLegacyIfNeeded() again and re-initializing must not duplicate.
        firstStore.migrateLegacyIfNeeded()
        let secondStore = AccountStore(defaults: defaults, secrets: secrets)
        #expect(secondStore.profiles == [migrated])

        // Deleting the migrated profile and re-initializing must not resurrect legacy keys.
        try secondStore.delete(id: migrated.id)
        let thirdStore = AccountStore(defaults: defaults, secrets: secrets)
        #expect(thirdStore.profiles.isEmpty)
    }

    @Test func legacyMigrationSkipsIncompleteKeysAndDefaultsInvalidPort() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }

        // Missing server -> no profile created.
        defaults.set("1001", forKey: "user")
        let storeEmpty = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(storeEmpty.profiles.isEmpty)

        // Fresh suite with valid user+server and invalid legacy port (0) -> defaults to 5060 / UDP.
        let (defaults2, suite2) = makeIsolatedDefaults()
        defer { defaults2.removePersistentDomain(forName: suite2) }
        defaults2.set("1004", forKey: "user")
        defaults2.set("pbx.local", forKey: "server")
        defaults2.set(0, forKey: "port")
        defaults2.set(false, forKey: "tcp")

        let store = AccountStore(defaults: defaults2, secrets: InMemorySecretStore())
        let migrated = try #require(store.profiles.first)
        #expect(migrated.port == 5060)
        #expect(migrated.transport == .udp)
        #expect(try store.password(for: migrated.id) == nil)
    }

    @Test func emptyPasswordDoesNotOverwriteOrCreateSecrets() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let secrets = InMemorySecretStore()
        let store = AccountStore(defaults: defaults, secrets: secrets)

        // A new profile saved with an empty password gets no secret.
        let created = try store.save(
            AccountDraft(user: "1001", password: "", domain: "pbx.local", portText: "5060")
        )
        #expect(try store.password(for: created.id) == nil)
        #expect(secrets.allSecrets.isEmpty)

        // Re-saving with a real password stores it; saving again with an empty one keeps it.
        var edit = AccountDraft(profile: created, password: "pw1")
        let updated = try store.save(edit)
        #expect(try store.password(for: updated.id) == "pw1")

        edit = AccountDraft(profile: updated, password: "")
        edit.label = "Renamed"
        let renamed = try store.save(edit)
        #expect(renamed.label == "Renamed")
        #expect(try store.password(for: renamed.id) == "pw1")
        #expect(secrets.allSecrets == [renamed.id.uuidString: "pw1"])
    }

    @Test func ephemeralStoreIsInMemoryOnlyAndLeavesDefaultsUntouched() throws {
        // An ephemeral store starts empty even when the suite holds legacy keys and profiles.
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set("1003", forKey: "user")
        defaults.set("127.0.0.1", forKey: "server")
        defaults.set(5080, forKey: "port")
        defaults.set(true, forKey: "tcp")

        let ephemeral = AccountStore.ephemeral()
        #expect(ephemeral.profiles.isEmpty)

        // It saves in memory.
        let saved = try ephemeral.save(
            AccountDraft(user: "2001", password: "pw", domain: "lab.local", portText: "5060")
        )
        #expect(ephemeral.profiles == [saved])
        #expect(try ephemeral.password(for: saved.id) == "pw")

        // Nothing reached UserDefaults: no profiles key, no migration flag.
        #expect(defaults.data(forKey: "accountProfiles") == nil)
        #expect(defaults.bool(forKey: "didMigrateLegacyAccount") == false)

        // A second ephemeral store shares nothing with the first.
        let another = AccountStore.ephemeral()
        #expect(another.profiles.isEmpty)

        // A persistent store over the same suite still migrates the legacy keys.
        let persistent = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(persistent.profiles.count == 1)
        #expect(persistent.profiles.first?.user == "1003")
        #expect(defaults.bool(forKey: "didMigrateLegacyAccount") == true)
    }

    // MARK: register switch

    /// Profiles as the previous version stored them: `autoRegister`, no `register`.
    private func legacyJSON(_ users: [String], autoRegister: Bool) throws -> (Data, [UUID]) {
        let profiles = users.map { AccountProfile(user: $0, domain: "pbx.local") }
        let objects = try JSONSerialization.jsonObject(with: JSONEncoder().encode(profiles)) as! [[String: Any]]
        let old = objects.map { object -> [String: Any] in
            var copy = object
            copy.removeValue(forKey: "register")
            copy["autoRegister"] = autoRegister
            return copy
        }
        return (try JSONSerialization.data(withJSONObject: old), profiles.map(\.id))
    }

    @Test func oldAutoRegisterDataMigratesToOneRegisterOnceAcrossReloads() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let (data, ids) = try legacyJSON(["1001", "1002"], autoRegister: true)
        defaults.set(data, forKey: "accountProfiles")
        defaults.set(ids[1].uuidString, forKey: "selectedAccountProfileID")
        defaults.set(true, forKey: "didMigrateLegacyAccount")

        let first = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(first.switchedOn.map(\.id) == [ids[1]])
        #expect(first.isSwitchedOn(id: ids[1]))
        #expect(!first.isSwitchedOn(id: ids[0]))
        // The old selection is read once for the migration, then it is gone from the defaults.
        #expect(defaults.string(forKey: "selectedAccountProfileID") == nil)

        // Switching the other one on must survive a reload: the migration runs once.
        first.setRegister(true, id: ids[0])
        let second = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(second.switchedOn.map(\.id) == [ids[0], ids[1]])
        #expect(defaults.bool(forKey: "didMigrateRegisterSwitch"))
    }

    @Test func migrationWithoutAStoredSelectionKeepsTheFirstProfileOn() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let (data, ids) = try legacyJSON(["1001", "1002"], autoRegister: true)
        defaults.set(data, forKey: "accountProfiles")
        defaults.set(true, forKey: "didMigrateLegacyAccount")

        let store = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(store.switchedOn.map(\.id) == [ids[0]])
    }

    @Test func profileJSONDecodesRegisterThenAutoRegisterThenFalseAndEncodesRegister() throws {
        let base = try JSONEncoder().encode(AccountProfile(user: "1", domain: "d", register: true))
        func decode(register: Bool?, autoRegister: Bool?) throws -> AccountProfile {
            var obj = try #require(JSONSerialization.jsonObject(with: base) as? [String: Any])
            obj["register"] = register
            obj["autoRegister"] = autoRegister
            return try JSONDecoder().decode(
                AccountProfile.self, from: JSONSerialization.data(withJSONObject: obj))
        }
        #expect(try decode(register: true, autoRegister: false).register == true)
        #expect(try decode(register: nil, autoRegister: true).register == true)
        #expect(try decode(register: nil, autoRegister: nil).register == false)
        let obj = try #require(JSONSerialization.jsonObject(with: base) as? [String: Any])
        #expect(obj["register"] as? Bool == true)
        #expect(obj["autoRegister"] as? Bool == true)
    }

    @Test func setRegisterSurvivesNewStoreAndIgnoresUnknownId() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        let a = try store.save(AccountDraft(user: "1001", domain: "pbx.local"))
        let b = try store.save(AccountDraft(user: "1002", domain: "pbx.local"))
        #expect(store.switchedOn.isEmpty)

        store.setRegister(true, id: b.id)
        store.setRegister(true, id: UUID())
        #expect(store.switchedOn.map(\.id) == [b.id])

        let reloaded = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(reloaded.isSwitchedOn(id: b.id))
        #expect(!reloaded.isSwitchedOn(id: a.id))

        reloaded.setRegister(false, id: b.id)
        #expect(AccountStore(defaults: defaults, secrets: InMemorySecretStore()).switchedOn.isEmpty)
    }

    @Test func ephemeralStoreKeepsSwitchInMemoryAndWritesNothing() throws {
        let key = "accountProfiles"
        let before = UserDefaults.standard.data(forKey: key)
        let store = AccountStore.ephemeral()
        let a = try store.save(AccountDraft(user: "1001", domain: "pbx.local"))
        store.setRegister(true, id: a.id)
        #expect(store.switchedOn.map(\.id) == [a.id])
        #expect(UserDefaults.standard.data(forKey: key) == before)
        #expect(UserDefaults.standard.object(forKey: "didMigrateRegisterSwitch") == nil)
    }

    @Test func duplicateUserAtDomainIsRefusedButEditingInPlaceIsNot() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let secrets = InMemorySecretStore()
        let store = AccountStore(defaults: defaults, secrets: secrets)
        let first = try store.save(AccountDraft(user: "1001", password: "pw1", domain: "pbx.local"))

        #expect(throws: AccountStoreError.duplicateAccount) {
            try store.save(AccountDraft(label: "Again", user: "1001", password: "pw2", domain: "pbx.local", portText: "5070"))
        }
        #expect(store.profiles == [first])
        #expect(secrets.allSecrets == [first.id.uuidString: "pw1"])

        // Another domain or another user is a different account.
        _ = try store.save(AccountDraft(user: "1001", password: "pw3", domain: "other.local"))
        let second = try store.save(AccountDraft(user: "1002", password: "pw4", domain: "pbx.local"))

        // The profile's own edit is allowed; moving it onto another profile's account is not.
        var edit = AccountDraft(profile: first, password: "")
        edit.label = "Renamed"
        #expect(try store.save(edit).label == "Renamed")
        var clash = AccountDraft(profile: second, password: "")
        clash.user = "1001"
        #expect(throws: AccountStoreError.duplicateAccount) { try store.save(clash) }
    }

    @Test func storedDuplicatesLoadUnchangedAndTheSecondCannotSwitchOn() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let a = AccountProfile(user: "1001", domain: "pbx.local")
        let b = AccountProfile(label: "Twin", user: "1001", domain: "pbx.local")
        defaults.set(try JSONEncoder().encode([a, b]), forKey: "accountProfiles")
        defaults.set(true, forKey: "didMigrateLegacyAccount")
        defaults.set(true, forKey: "didMigrateRegisterSwitch")

        let store = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(store.profiles == [a, b])
        #expect(!store.isDuplicateOfEarlier(id: a.id))
        #expect(store.isDuplicateOfEarlier(id: b.id))
        #expect(!store.isDuplicateOfEarlier(id: UUID()))

        // The twin's own edit still saves.
        var edit = AccountDraft(profile: b, password: "")
        edit.label = "Twin 2"
        #expect(try store.save(edit).label == "Twin 2")
    }

    @Test func profileEncodesBothRegisterKeysAndDecodesByRegister() throws {
        let profile = AccountProfile(user: "1001", domain: "pbx.local", register: true)
        let json = try #require(
            try JSONSerialization.jsonObject(with: JSONEncoder().encode(profile)) as? [String: Any])
        #expect(json["register"] as? Bool == true)
        #expect(json["autoRegister"] as? Bool == true)

        var conflicting = json
        conflicting["register"] = false
        conflicting["autoRegister"] = true
        let decoded = try JSONDecoder().decode(
            AccountProfile.self, from: JSONSerialization.data(withJSONObject: conflicting))
        #expect(decoded.register == false)
    }

    @Test func autoRegisterAtLaunchSwitchesTheFirstProfileOnWithoutStoringIt() throws {
        let (defaults, suite) = makeIsolatedDefaults()
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        let first = try store.save(AccountDraft(user: "1001", password: "a", domain: "pbx.local"))
        _ = try store.save(AccountDraft(user: "1002", password: "b", domain: "pbx.local"))

        #expect(store.profilesToRegisterAtLaunch(autoRegister: false).isEmpty)
        #expect(store.profilesToRegisterAtLaunch(autoRegister: true).map(\.id) == [first.id])
        #expect(!store.isSwitchedOn(id: first.id))
        let reloaded = AccountStore(defaults: defaults, secrets: InMemorySecretStore())
        #expect(reloaded.switchedOn.isEmpty)

        // With a switch already on, the stored switches decide.
        store.setRegister(true, id: store.profiles[1].id)
        #expect(store.profilesToRegisterAtLaunch(autoRegister: true).map(\.user) == ["1002"])
    }
}
