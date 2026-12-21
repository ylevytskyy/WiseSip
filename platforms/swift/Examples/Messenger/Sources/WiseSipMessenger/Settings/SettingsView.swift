import MessengerKit
import SwiftData
import SwiftUI

/// Accounts, the profile name and the appearance. Logic lives in `AccountForm` and `AccountService`.
struct SettingsView: View {
    @Environment(AccountService.self) private var accounts
    @Environment(\.modelContext) private var context
    @Query(sort: \AccountProfile.user) private var profiles: [AccountProfile]
    @AppStorage(AppearanceStore.key) private var appearanceRaw = Appearance.system.rawValue
    @State private var editing: AccountProfile?
    @State private var adding = false
    @State private var failure: String?

    var body: some View {
        Form {
            Section {
                ForEach(profiles) { profile in
                    row(profile)
                }
                Button { adding = true } label: {
                    Label { Text("settings.addAccount", tableName: "Settings") } icon: { Image(systemName: "plus") }
                }
            } header: { Text("settings.accounts", tableName: "Settings") }
            Section {
                Picker(selection: $appearanceRaw) {
                    ForEach(Appearance.allCases, id: \.self) { value in
                        Text(LocalizedStringKey("settings.appearance.\(value.rawValue)"), tableName: "Settings")
                            .tag(value.rawValue)
                    }
                } label: { Text("settings.appearance", tableName: "Settings") }
            } header: { Text("settings.appearance", tableName: "Settings") }
            if let failure {
                Section { Text(verbatim: failure).foregroundStyle(.red) }
            }
        }
        .formStyle(.grouped)
        .navigationTitle(Text("tab.settings", tableName: "Common"))
        .sheet(isPresented: $adding) { AccountEditorView(profile: nil) }
        .sheet(item: $editing) { profile in AccountEditorView(profile: profile) }
    }

    @ViewBuilder private func row(_ profile: AccountProfile) -> some View {
        let user = profile.user
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                VStack(alignment: .leading) {
                    Text(verbatim: profile.profileName.isEmpty ? user : profile.profileName).font(.headline)
                    Text(verbatim: "\(user)@\(profile.domain):\(profile.port) · \(profile.transportRaw.uppercased())")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Text(statusKey(accounts.status(of: user)), tableName: "Settings").font(.caption).foregroundStyle(.secondary)
            }
            if accounts.notice(of: user) == .newIdentity {
                HStack {
                    Text("settings.notice.newIdentity", tableName: "Settings").font(.caption).foregroundStyle(.orange)
                    Spacer()
                    Button { accounts.dismissNotice(of: user) } label: { Text("settings.notice.dismiss", tableName: "Settings") }
                }
            }
            HStack {
                Toggle(isOn: Binding(get: { profile.registers }, set: { on in
                    Task {
                        do { try await accounts.setRegisters(on, for: profile) } catch { failure = String(describing: error) }
                    }
                })) { Text("settings.registers", tableName: "Settings") }
                Button { editing = profile } label: { Text("settings.edit", tableName: "Settings") }
                Button(role: .destructive) {
                    Task {
                        do { try await accounts.remove(profile) } catch { failure = String(describing: error) }
                    }
                } label: { Text("settings.remove", tableName: "Settings") }
            }
            .buttonStyle(.borderless)
        }
    }

    private func statusKey(_ state: RegistrationState) -> LocalizedStringKey {
        switch state {
        case .registering: "settings.status.registering"
        case .registered: "settings.status.registered"
        case .failed: "settings.status.failed"
        case .stopped: "settings.status.stopped"
        }
    }
}
