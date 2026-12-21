import SwiftUI
import WiseSip
import WiseSipDemoKit

/// Split-view modal sheet for creating, editing, deleting, and switching saved SIP Account Profiles.
struct AccountEditorView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer
    @Environment(\.dismiss) private var dismiss

    @State private var selectedListID: UUID?
    @State private var draft = AccountDraft()
    @State private var validationErrors: [AccountValidationError] = []
    @State private var pendingDeleteProfile: AccountProfile?
    @State private var passwordLoadTask: Task<Void, Never>?
    @State private var saveFailedMessage: String?

    /// The profile of the draft is switched on: saving it registers it again.
    private var isEditingLiveProfile: Bool {
        guard let id = draft.id else { return false }
        return model.accountStore.isSwitchedOn(id: id)
    }

    /// The account of this profile is in a call: it cannot be saved, deleted or switched off.
    private func hasCall(_ id: UUID?) -> Bool {
        guard let id else { return false }
        return model.sessions.contains { $0.profileID == id && $0.hasCall }
    }

    private var canSaveCurrentDraft: Bool {
        guard !model.isEphemeralCLISession else { return false }
        return model.canModifyProfile(id: draft.id)
    }

    private var canDeleteSelected: Bool {
        guard !model.isEphemeralCLISession,
            let id = selectedListID,
            model.accountStore.profiles.contains(where: { $0.id == id })
        else { return false }
        return model.canModifyProfile(id: id)
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: DesignTokens.Spacing.sm) {
                Text(localizer.string(.accountEditorTitle))
                    .font(DesignTokens.Typography.title)
                Spacer()
                Button {
                    dismiss()
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 16))
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(localizer.string(.accountEditorDone))
            }
            .padding(.horizontal, DesignTokens.Spacing.lg)
            .padding(.vertical, DesignTokens.Spacing.md)
            .background(theme.panel)

            Divider().overlay(theme.hairline)

            HStack(spacing: 0) {
                profileListPane
                    .frame(width: 240)
                    .background(theme.panel)

                Divider().overlay(theme.hairline)

                editorFormPane
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(theme.stage)
            }

            Divider().overlay(theme.hairline)

            bottomBar
                .padding(.horizontal, DesignTokens.Spacing.lg)
                .padding(.vertical, DesignTokens.Spacing.md)
                .background(theme.panel)
        }
        .frame(minWidth: 660, minHeight: 460)
        .onAppear {
            loadInitialSelection()
        }
        .onDisappear {
            passwordLoadTask?.cancel()
        }
        .alert(
            localizer.string(.accountEditorDeleteConfirmTitle),
            isPresented: Binding(
                get: { pendingDeleteProfile != nil },
                set: { if !$0 { pendingDeleteProfile = nil } }
            ),
            presenting: pendingDeleteProfile
        ) { profile in
            Button(localizer.string(.accountEditorCancel), role: .cancel) {
                pendingDeleteProfile = nil
            }
            Button(localizer.string(.accountEditorDeleteConfirmAction), role: .destructive) {
                deleteConfirmed(profile)
            }
        } message: { profile in
            Text(localizer.string(.accountEditorDeleteConfirmMessage, profile.displayName))
        }
    }

    // MARK: - Left Pane

    private var profileListPane: some View {
        VStack(spacing: 0) {
            if model.accountStore.profiles.isEmpty {
                VStack(spacing: DesignTokens.Spacing.sm) {
                    Image(systemName: "person.crop.circle.badge.plus")
                        .font(.system(size: 28))
                        .foregroundStyle(.tertiary)
                    Text(localizer.string(.accountEditorEmptyList))
                        .font(DesignTokens.Typography.caption)
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                }
                .padding(DesignTokens.Spacing.lg)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(spacing: DesignTokens.Spacing.xxs) {
                        ForEach(model.accountStore.profiles) { profile in
                            profileRow(profile)
                        }
                    }
                    .padding(DesignTokens.Spacing.sm)
                }
            }

            Divider().overlay(theme.hairline)

            HStack(spacing: DesignTokens.Spacing.xs) {
                Button {
                    startNewProfile()
                } label: {
                    Image(systemName: "plus")
                        .frame(width: 24, height: 22)
                }
                .buttonStyle(.borderless)
                .disabled(model.isEphemeralCLISession)
                .help(localizer.string(.accountEditorAddButton))
                .accessibilityLabel(localizer.string(.accountEditorAddButton))

                Button {
                    if let id = selectedListID,
                        let profile = model.accountStore.profiles.first(where: { $0.id == id })
                    {
                        pendingDeleteProfile = profile
                    }
                } label: {
                    Image(systemName: "minus")
                        .frame(width: 24, height: 22)
                }
                .buttonStyle(.borderless)
                .disabled(!canDeleteSelected)
                .help(localizer.string(.accountEditorDeleteButton))
                .accessibilityLabel(localizer.string(.accountEditorDeleteButton))

                Spacer()
            }
            .padding(.horizontal, DesignTokens.Spacing.sm)
            .padding(.vertical, DesignTokens.Spacing.xs)
        }
    }

    private func profileRow(_ profile: AccountProfile) -> some View {
        let isSelectedInList = selectedListID == profile.id
        let isOn = model.accountStore.isSwitchedOn(id: profile.id)
        let registration = model.registration(for: profile.id)
        let busy = hasCall(profile.id)
        let dot: Color =
            switch registration {
            case .registered: theme.green
            case .registering: theme.amber
            case .failed: theme.red
            case .idle: theme.hairline
            }
        let transportText = profile.transport == .tcp ? "TCP" : "UDP"

        return HStack(spacing: DesignTokens.Spacing.xs) {
            Button {
                selectForEditing(profile)
            } label: {
                HStack(spacing: DesignTokens.Spacing.sm) {
                    Circle().fill(dot).frame(width: 8, height: 8)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(profile.displayName)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                        Text("\(profile.user)@\(profile.domain):" + String(profile.port) + " · \(transportText)")
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                        if isOn {
                            RegistrationBadge(state: registration)
                        }
                        if busy {
                            Text(localizer.string(.accountEditorRegisterBusy))
                                .font(.system(size: 10))
                                .foregroundStyle(theme.amber)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Toggle(
                localizer.string(.accountEditorRegisterSwitch),
                isOn: Binding(
                    get: { model.accountStore.isSwitchedOn(id: profile.id) },
                    set: { model.setRegister($0, for: profile.id) }
                )
            )
            .labelsHidden()
            .toggleStyle(.switch)
            .controlSize(.small)
            .disabled(!model.canModifyProfile(id: profile.id))
            .help(busy ? localizer.string(.accountEditorRegisterBusy) : localizer.string(.accountEditorRegisterSwitch))
            .accessibilityLabel(localizer.string(.accountEditorRegisterSwitch))
        }
        .padding(.horizontal, DesignTokens.Spacing.sm)
        .padding(.vertical, DesignTokens.Spacing.xs)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            isSelectedInList ? theme.cardHover : Color.clear,
            in: RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
                .stroke(isSelectedInList ? theme.violet.opacity(0.45) : Color.clear)
        )
    }

    // MARK: - Right Pane

    private var editorFormPane: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: DesignTokens.Spacing.lg) {
                Text(
                    draft.id == nil
                        ? localizer.string(.accountEditorNewAccountTitle)
                        : localizer.string(.accountEditorEditAccountTitle)
                )
                .font(DesignTokens.Typography.headline)

                if model.isEphemeralCLISession {
                    noticeBanner(
                        localizer.string(.accountEditorEphemeralNotice),
                        symbol: "terminal.fill",
                        tint: theme.amber
                    )
                } else if hasCall(draft.id) {
                    noticeBanner(
                        localizer.string(.accountEditorActiveCallNotice),
                        symbol: "phone.fill",
                        tint: theme.amber
                    )
                }

                if let saveFailedMessage {
                    noticeBanner(saveFailedMessage, symbol: "exclamationmark.triangle.fill", tint: theme.red)
                }

                VStack(alignment: .leading, spacing: DesignTokens.Spacing.sm) {
                    DSSectionHeader(localizer.string(.accountEditorSectionIdentity))

                    DSField(
                        label: localizer.string(.accountEditorFieldLabel),
                        symbol: "tag.fill"
                    ) {
                        TextField(localizer.string(.accountEditorFieldLabelPlaceholder), text: $draft.label)
                    }

                    DSField(
                        label: localizer.string(.accountEditorFieldUser),
                        symbol: "person.fill",
                        error: validationErrorText(for: .emptyUser)
                    ) {
                        TextField(localizer.string(.accountEditorFieldUserPlaceholder), text: $draft.user)
                    }

                    DSField(
                        label: localizer.string(.accountEditorFieldPassword),
                        symbol: "key.fill"
                    ) {
                        SecureField(localizer.string(.accountEditorFieldPasswordPlaceholder), text: $draft.password)
                    }
                }

                VStack(alignment: .leading, spacing: DesignTokens.Spacing.sm) {
                    DSSectionHeader(localizer.string(.accountEditorSectionServer))

                    HStack(alignment: .top, spacing: DesignTokens.Spacing.sm) {
                        DSField(
                            label: localizer.string(.accountEditorFieldDomain),
                            symbol: "server.rack",
                            error: validationErrorText(for: .emptyDomain)
                        ) {
                            TextField(localizer.string(.accountEditorFieldDomainPlaceholder), text: $draft.domain)
                        }

                        DSField(
                            label: localizer.string(.accountEditorFieldPort),
                            error: validationErrorText(for: .invalidPort)
                        ) {
                            TextField(localizer.string(.accountEditorFieldPortPlaceholder), text: $draft.portText)
                                .monospacedDigit()
                        }
                        .frame(width: 110)
                    }

                    VStack(alignment: .leading, spacing: DesignTokens.Spacing.xxs) {
                        Text(localizer.string(.accountEditorFieldTransport))
                            .font(DesignTokens.Typography.caption)
                            .foregroundStyle(.secondary)
                        Picker(localizer.string(.accountEditorFieldTransport), selection: $draft.transport) {
                            Text("UDP").tag(Phone.Transport.udp)
                            Text("TCP").tag(Phone.Transport.tcp)
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                        .frame(maxWidth: 200)
                    }

                    DSField(
                        label: localizer.string(.accountEditorFieldOutboundProxy),
                        symbol: "arrow.triangle.branch"
                    ) {
                        TextField(
                            localizer.string(.accountEditorFieldOutboundProxyPlaceholder),
                            text: $draft.outboundProxyText
                        )
                    }
                }
            }
            .padding(DesignTokens.Spacing.lg)
            .disabled(!canSaveCurrentDraft)
        }
    }

    private func noticeBanner(_ text: String, symbol: String, tint: Color) -> some View {
        HStack(alignment: .top, spacing: DesignTokens.Spacing.sm) {
            Image(systemName: symbol)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(tint)
                .padding(.top, 1)
            Text(text)
                .font(DesignTokens.Typography.caption)
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(DesignTokens.Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
                .stroke(tint.opacity(0.3))
        )
    }

    // MARK: - Bottom Bar

    private var bottomBar: some View {
        HStack(spacing: DesignTokens.Spacing.sm) {
            DSSecondaryButton(localizer.string(.accountEditorDone)) {
                dismiss()
            }
            .fixedSize(horizontal: true, vertical: false)
            .keyboardShortcut(.cancelAction)

            Spacer()

            let saveTitle =
                (isEditingLiveProfile && canSaveCurrentDraft)
                ? localizer.string(.accountEditorSaveAndRegister)
                : localizer.string(.accountEditorSave)

            DSPrimaryButton(saveTitle) {
                saveDraft()
            }
            .fixedSize(horizontal: true, vertical: false)
            .disabled(!canSaveCurrentDraft)
            .keyboardShortcut(.defaultAction)
        }
    }

    // MARK: - Actions

    private func loadInitialSelection() {
        if let profile = model.accountStore.profiles.first {
            selectForEditing(profile)
        } else {
            startNewProfile()
        }
    }

    private func startNewProfile() {
        passwordLoadTask?.cancel()
        selectedListID = nil
        draft = AccountDraft()
        validationErrors = []
        saveFailedMessage = nil
    }

    private func selectForEditing(_ profile: AccountProfile) {
        passwordLoadTask?.cancel()
        selectedListID = profile.id
        draft = AccountDraft(profile: profile, password: "")
        validationErrors = []
        saveFailedMessage = nil

        let profileID = profile.id
        passwordLoadTask = Task {
            let loadedPassword = await model.loadPassword(for: profileID)
            guard !Task.isCancelled, selectedListID == profileID else { return }
            draft.password = loadedPassword
        }
    }

    private func saveDraft() {
        // The switch of the list is the truth: a draft read before it was flipped must not undo it.
        if let id = draft.id { draft.register = model.accountStore.isSwitchedOn(id: id) }
        switch model.saveProfile(draft) {
        case .success(let saved):
            validationErrors = []
            saveFailedMessage = nil
            selectedListID = saved.id
            draft = AccountDraft(profile: saved, password: draft.password)
        case .failure(.invalid(let errors)):
            validationErrors = errors
            saveFailedMessage = nil
        case .failure(.refused):
            break
        case .failure(.storage):
            saveFailedMessage = localizer.string(.accountSaveFailed)
        }
    }

    private func deleteConfirmed(_ profile: AccountProfile) {
        pendingDeleteProfile = nil
        model.deleteProfile(id: profile.id)
        if let next = model.accountStore.profiles.first {
            selectForEditing(next)
        } else {
            startNewProfile()
        }
    }

    private func validationErrorText(for error: AccountValidationError) -> String? {
        guard validationErrors.contains(error) else { return nil }
        switch error {
        case .emptyUser: return localizer.string(.accountEditorErrorEmptyUser)
        case .emptyDomain: return localizer.string(.accountEditorErrorEmptyDomain)
        case .invalidPort: return localizer.string(.accountEditorErrorInvalidPort)
        }
    }
}
