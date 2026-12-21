import MessengerKit
import SwiftData
import SwiftUI
import UniformTypeIdentifiers

/// Adds an account (`profile` nil) or edits one. Saves through `AccountService`.
struct AccountEditorView: View {
    let profile: AccountProfile?
    @Environment(AccountService.self) private var accounts
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @Query private var stored: [AccountProfile]
    @State private var form: AccountForm
    @State private var error: String?
    @State private var importing = false
    @State private var saving = false

    init(profile: AccountProfile?) {
        self.profile = profile
        _form = State(initialValue: profile.map { AccountForm(profile: $0) } ?? AccountForm())
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    TextField(text: $form.user) { Text("editor.user", tableName: "Settings") }
                        .disabled(profile != nil)
                    SecureField(text: $form.password) { Text("editor.password", tableName: "Settings") }
                    TextField(text: $form.domain) { Text("editor.domain", tableName: "Settings") }
                    TextField(text: $form.profileName) { Text("editor.profileName", tableName: "Settings") }
                }
                Section {
                    Picker(selection: Binding(get: { form.transport }, set: { form.setTransport($0) })) {
                        ForEach(FormTransport.allCases, id: \.self) { value in
                            Text(verbatim: value.rawValue.uppercased()).tag(value)
                        }
                    } label: { Text("editor.transport", tableName: "Settings") }
                    TextField(text: $form.portText) { Text("editor.port", tableName: "Settings") }
                    if form.showsUDPWarning {
                        Label { Text("editor.udpWarning", tableName: "Settings") } icon: {
                            Image(systemName: "exclamationmark.triangle")
                        }
                        .foregroundStyle(.orange)
                    }
                    Toggle(isOn: $form.registers) { Text("editor.registers", tableName: "Settings") }
                }
                Section {
                    HStack {
                        Text(verbatim: form.caFileName ?? "")
                        Spacer()
                        Button { importing = true } label: { Text("editor.importCA", tableName: "Settings") }
                    }
                } header: { Text("editor.ca", tableName: "Settings") }
                if let error {
                    Section { Text(verbatim: error).foregroundStyle(.red) }
                }
            }
            .formStyle(.grouped)
            .navigationTitle(Text(profile == nil ? "editor.titleNew" : "editor.titleEdit", tableName: "Settings"))
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { dismiss() } label: { Text("editor.cancel", tableName: "Settings") }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button { save() } label: { Text("editor.save", tableName: "Settings") }.disabled(saving)
                }
            }
            .fileImporter(isPresented: $importing, allowedContentTypes: [.item]) { result in
                do {
                    form.caFileName = try CAImport.copy(result.get(), to: model.dataDirectory)
                } catch {
                    self.error = String(localized: "editor.error.import", table: "Settings")
                }
            }
        }
        #if os(macOS)
        .frame(minWidth: 420, minHeight: 480)
        #endif
    }

    private func save() {
        if let problem = form.validate(otherUsers: Set(stored.filter { $0 !== profile }.map(\.user))) {
            error = String(localized: String.LocalizationValue(Self.key(problem)), table: "Settings")
            return
        }
        saving = true
        Task {
            defer { saving = false }
            do {
                let target = profile ?? form.makeProfile()
                if profile != nil { form.apply(to: target) }
                try await accounts.save(target, password: form.password)
                dismiss()
            } catch {
                self.error = String(describing: error)
            }
        }
    }

    private static func key(_ problem: AccountFormError) -> String {
        switch problem {
        case .emptyUser: "editor.error.user"
        case .emptyDomain: "editor.error.domain"
        case .emptyPassword: "editor.error.password"
        case .badPort: "editor.error.port"
        case .duplicateUser: "editor.error.duplicate"
        }
    }
}
