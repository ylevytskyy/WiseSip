import SwiftUI
import WiseSipDemoKit

struct SidebarView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 9) {
                BrandMark(size: 26)
                Text("WiseSip").font(DesignTokens.Typography.title)
                Spacer()
                RegistrationBadge(state: model.status.registration)
            }
            .padding(.top, Theme.titleBarInset)

            if model.isRegistered {
                AccountChip(model: model)
                SourcePicker(model: model)
                DialerView(model: model)
                RecentsView(model: model)
            } else {
                SignInCard(model: model)
                SourcePicker(model: model)
                Spacer(minLength: 0)
                Text(localizer.string(.sidebarFooterNote))
                    .font(DesignTokens.Typography.caption).foregroundStyle(.tertiary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, DesignTokens.Spacing.lg).padding(.bottom, 14)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(theme.panel)
    }
}

extension PhoneModel {
    /// The switched-on accounts in the order of the account list (the order they came up in varies).
    var listedSessions: [AccountSession] {
        func rank(_ session: AccountSession) -> Int {
            accountStore.profiles.firstIndex { $0.id == session.profileID } ?? Int.max
        }
        return sessions.sorted { rank($0) < rank($1) }
    }
}

struct RegistrationBadge: View {
    let state: RegistrationState
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    private var look: (String, Color) {
        switch state {
        case .registered: (localizer.string(.registrationOnline), theme.green)
        case .registering: (localizer.string(.registrationConnecting), theme.amber)
        case .failed: (localizer.string(.registrationFailed), theme.red)
        case .idle: (localizer.string(.registrationOffline), .gray)
        }
    }

    var body: some View {
        HStack(spacing: 5) {
            Circle().fill(look.1).frame(width: 7, height: 7)
                .shadow(color: look.1.opacity(0.8), radius: 3)
            Text(look.0).font(.system(size: 11, weight: .semibold)).foregroundStyle(look.1)
        }
        .padding(.horizontal, DesignTokens.Spacing.sm).padding(.vertical, DesignTokens.Spacing.xxs)
        .background(look.1.opacity(0.13), in: Capsule())
        .animation(.default, value: state)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(localizer.string(.registrationAccessibility, look.0))
    }
}

/// The account form, shown until the phone is registered.
struct SignInCard: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer
    @FocusState private var focus: Field?

    private enum Field { case user, password, server, port }

    private var failure: String? {
        if case .failed(let reason) = model.status.registration { reason } else { nil }
    }

    var body: some View {
        let busy = model.isRegistering
        VStack(alignment: .leading, spacing: 10) {
            Text(localizer.string(.signInTitle)).font(DesignTokens.Typography.headline)
            Text(localizer.string(.signInSubtitle)).font(DesignTokens.Typography.caption).foregroundStyle(.secondary)
            if !model.accountStore.profiles.isEmpty && model.sessions.isEmpty {
                Text(localizer.string(.accountsNoneOn)).font(DesignTokens.Typography.caption).foregroundStyle(.secondary)
            }

            if !model.isEphemeralCLISession && model.accountStore.profiles.count > 1 {
                Picker(
                    localizer.string(.accountMenuLabel),
                    selection: Binding(
                        get: {
                            model.accountStore.profiles.first { $0.user == model.user && $0.domain == model.server }?.id
                        },
                        set: { if let id = $0 { model.fillForm(from: id) } }
                    )
                ) {
                    ForEach(model.accountStore.profiles) { profile in
                        Text(profile.displayName).tag(Optional(profile.id))
                    }
                }
                .labelsHidden()
                .disabled(busy)
            }

            DSField(symbol: "person.fill", helpText: localizer.string(.signInUserHelp)) {
                TextField(localizer.string(.signInUserPlaceholder), text: $model.user).focused($focus, equals: .user)
                    .onSubmit { focus = .password }
                    .disabled(busy)
            }
            DSField(symbol: "key.fill", helpText: localizer.string(.signInPasswordPlaceholder)) {
                SecureField(localizer.string(.signInPasswordPlaceholder), text: $model.password).focused($focus, equals: .password)
                    .onSubmit { focus = .server }
                    .disabled(busy)
            }
            HStack(spacing: DesignTokens.Spacing.sm) {
                DSField(symbol: "server.rack", helpText: localizer.string(.signInServerPlaceholder)) {
                    TextField(localizer.string(.signInServerPlaceholder), text: $model.server).focused($focus, equals: .server)
                        .onSubmit(submit)
                        .disabled(busy)
                }
                DSField(helpText: localizer.string(.signInPortPlaceholder)) {
                    TextField(localizer.string(.signInPortPlaceholder), text: $model.portText).focused($focus, equals: .port)
                        .onSubmit(submit).monospacedDigit()
                        .disabled(busy)
                }
                .frame(width: 62)
            }
            Picker(localizer.string(.signInTransport), selection: $model.tcp) {
                Text("UDP").tag(false)
                Text("TCP").tag(true)
            }
            .pickerStyle(.segmented).labelsHidden()
            .accessibilityLabel(localizer.string(.signInTransport))

            if let failure {
                Label(failure, systemImage: "exclamationmark.triangle.fill")
                    .font(DesignTokens.Typography.caption).foregroundStyle(theme.red)
                    .fixedSize(horizontal: false, vertical: true)
                    .transition(.opacity)
            }

            if busy {
                Button { model.unregister() } label: {
                    let shape = RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous)
                    HStack(spacing: DesignTokens.Spacing.sm) {
                        ProgressView().controlSize(.small)
                        Text(localizer.string(.signInConnectingCancel))
                    }
                    .frame(maxWidth: .infinity).frame(height: 34)
                    .background(theme.controlFill, in: shape)
                    .overlay(shape.stroke(theme.hairline))
                }
                .buttonStyle(PressStyle())
            } else {
                DSPrimaryButton(localizer.string(.signInRegister), action: submit)
                    .disabled(!model.canRegister)
                    .keyboardShortcut(.defaultAction)
            }

            DSSecondaryButton(localizer.string(.accountManageAction), symbol: "person.2.fill") {
                model.showAccountEditor = true
            }
        }
        .padding(14)
        .card(radius: DesignTokens.Radius.lg)
        .animation(.default, value: failure)
        .onAppear { if model.user.isEmpty { focus = .user } }
    }

    private func submit() {
        if model.canRegister, !model.isRegistering { model.register() }
    }
}

/// Every switched-on account with its registration; the menu manages accounts and switches them all off.
struct AccountChip: View {
    @Bindable var model: PhoneModel
    @Environment(Localizer.self) private var localizer
    @AppStorage("themeMode") private var themeModeRaw: String = ThemeMode.system.rawValue

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.Spacing.sm) {
            HStack {
                Text(localizer.string(.accountsTitle)).font(.system(size: 11, weight: .semibold)).foregroundStyle(.secondary)
                Spacer(minLength: 0)
                menu
            }
            ForEach(model.listedSessions, id: \.key) { session in
                HStack(spacing: DesignTokens.Spacing.sm) {
                    Avatar(peer: Peer(session.account.user), size: 30)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(session.label).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                        Text("\(session.account.user) · \(session.account.transport == .tcp ? "TCP" : "UDP")")
                            .font(DesignTokens.Typography.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 0)
                    RegistrationBadge(state: session.status.registration).fixedSize()
                }
                .help(session.key + ":" + String(session.account.port))
            }
        }
        .padding(10)
        .card(radius: DesignTokens.Radius.lg)
    }

    private var registeredLines: [(key: AccountKey, text: String)] {
        model.listedSessions.compactMap { session in
            guard case .registered(let expires) = session.status.registration, let at = session.registeredAt else { return nil }
            return (session.key, "\(session.label): " + localizer.string(.accountRegisteredStatus, PhoneModel.time(at), expires / 60))
        }
    }

    private func appearanceLabel(_ mode: ThemeMode) -> String {
        switch mode {
        case .system: localizer.string(.appearanceSystem)
        case .light: localizer.string(.appearanceLight)
        case .dark: localizer.string(.appearanceDark)
        }
    }

    private var menu: some View {
        Menu {
            let lines = registeredLines
            ForEach(lines, id: \.key) { line in Text(line.text) }
            if !lines.isEmpty { Divider() }
            Button(localizer.string(.accountManageAction), systemImage: "person.2") {
                model.showAccountEditor = true
            }
            Divider()
            // Appearance and Language, as in the View menu: the Expo sample has them here, with no menu bar.
            Picker(localizer.string(.menuAppearance), selection: Binding(
                get: { ThemeMode(rawValue: themeModeRaw) ?? .system },
                set: { themeModeRaw = $0.rawValue }
            )) {
                ForEach(ThemeMode.allCases) { mode in Text(appearanceLabel(mode)).tag(mode) }
            }
            Picker(localizer.string(.menuLanguage), selection: Binding(
                get: { localizer.language },
                set: { localizer.language = $0 }
            )) {
                ForEach(AppLanguage.allCases) { lang in Text(lang.title(in: localizer)).tag(lang) }
            }
            Divider()
            Button(localizer.string(.accountUnregisterAction), systemImage: "rectangle.portrait.and.arrow.right") {
                model.unregister()
            }
        } label: {
            Image(systemName: "ellipsis.circle").font(.system(size: 15))
        }
        .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
        .help(localizer.string(.accountMenuLabel))
        .accessibilityLabel(localizer.string(.accountMenuLabel))
    }
}

/// What a call sends: the camera and microphone, or the Core's test pattern and tone.
struct SourcePicker: View {
    @Bindable var model: PhoneModel
    @Environment(Localizer.self) private var localizer

    var body: some View {
        Picker(localizer.string(.sourcePickerLabel), selection: $model.useSyntheticSource) {
            Label(localizer.string(.sourceCameraAndMic), systemImage: "video.fill").tag(false)
            Label(localizer.string(.sourceTestPattern), systemImage: "square.grid.3x3.fill").tag(true)
        }
        .pickerStyle(.segmented).labelsHidden()
        .disabled(!model.isCallIdle || !model.canChangeSource)
        .help(localizer.string(.sourcePickerHelp))
        .accessibilityLabel(localizer.string(.sourcePickerLabel))
    }
}

struct DialerView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer
    @FocusState private var focused: Bool

    /// The account the dialer calls from: the chosen one while it is on, else the model's default.
    private var fromSelection: Binding<AccountKey?> {
        Binding(
            get: { model.dialSession?.key },
            set: { model.dialFromKey = $0 }
        )
    }

    var body: some View {
        let inCall = model.isCallActive
        VStack(spacing: DesignTokens.Spacing.md) {
            if model.sessions.isEmpty {
                Text(localizer.string(.accountsNoneOn))
                    .font(DesignTokens.Typography.caption).foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else if model.sessions.count >= 2 {
                HStack {
                    Text(localizer.string(.dialerFromAccount)).font(DesignTokens.Typography.caption)
                        .foregroundStyle(.secondary)
                    Picker(localizer.string(.dialerFromAccount), selection: fromSelection) {
                        ForEach(model.listedSessions, id: \.key) { session in
                            Text(session.label).tag(Optional(session.key))
                        }
                    }
                    .labelsHidden()
                    .accessibilityLabel(localizer.string(.dialerFromAccount))
                }
            }
            HStack(spacing: DesignTokens.Spacing.xs) {
                if inCall {
                    Text(model.sentDigits.isEmpty ? localizer.string(.dialerKeysSendTones) : model.sentDigits)
                        .font(.system(size: model.sentDigits.isEmpty ? 16 : 22, weight: .medium, design: .rounded))
                        .foregroundStyle(model.sentDigits.isEmpty ? .secondary : .primary)
                        .lineLimit(1).truncationMode(.head)
                        .frame(maxWidth: .infinity)
                } else {
                    TextField(localizer.string(.dialerTargetPlaceholder), text: $model.dialTarget)
                        .textFieldStyle(.plain)
                        .font(.system(size: model.dialTarget.isEmpty ? 13 : 22, weight: .medium, design: .rounded))
                        .multilineTextAlignment(.center)
                        .focused($focused)
                        .onSubmit { model.call(video: true) }
                    if !model.dialTarget.isEmpty {
                        Button { model.dialTarget.removeLast() } label: {
                            Image(systemName: "delete.left.fill").foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                        .help(localizer.string(.dialerDeleteHelp))
                        .accessibilityLabel(localizer.string(.dialerDeleteAccessibility))
                    }
                }
            }
            .frame(height: 34)

            KeypadView { key in
                if inCall { model.sendDigit(key) } else { model.dialTarget += key }
            }

            HStack(spacing: 10) {
                callButton(
                    localizer.string(.dialerVideo),
                    accessibilityLabel: localizer.string(.dialerVideoCallAccessibility),
                    symbol: "video.fill",
                    filled: true
                ) { model.call(video: true) }
                    .keyboardShortcut(.return, modifiers: .command)
                callButton(
                    localizer.string(.dialerAudio),
                    accessibilityLabel: localizer.string(.dialerAudioCallAccessibility),
                    symbol: "phone.fill",
                    filled: false
                ) { model.call(video: false) }
            }
            .disabled(!model.canCall)
            .opacity(model.canCall ? 1 : 0.45)
        }
        .padding(.vertical, DesignTokens.Spacing.md).padding(.horizontal, 10)
        .frame(maxWidth: .infinity)
        .card(radius: DesignTokens.Radius.lg)
        .onAppear { focused = true }
    }

    private func callButton(_ title: String, accessibilityLabel: String, symbol: String, filled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: symbol)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(filled ? .white : theme.green)
                .frame(maxWidth: .infinity).frame(height: 36)
                .background(filled ? theme.green : theme.green.opacity(0.16), in: Capsule())
        }
        .buttonStyle(PressStyle())
        .help(accessibilityLabel)
        .accessibilityLabel(accessibilityLabel)
    }
}

/// The calls of this session; a click calls again.
struct RecentsView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.Spacing.xs) {
            DSSectionHeader(
                localizer.string(.recentsTitle),
                trailing: model.history.missedCount > 0 ? localizer.string(.recentsMissedCount, model.history.missedCount) : nil,
                trailingColor: theme.red
            )
            if model.history.records.isEmpty {
                Text(localizer.string(.recentsEmpty))
                    .font(DesignTokens.Typography.caption).foregroundStyle(.tertiary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            } else {
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(model.history.records) { record in
                            RecentRow(record: record, canCall: model.isCallIdle) { model.redial(record) }
                        }
                    }
                }
                .scrollIndicators(.never)
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
    }
}

struct RecentRow: View {
    let record: CallRecord
    let canCall: Bool
    let redial: () -> Void
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer
    @State private var hovering = false

    private var look: (symbol: String, tint: Color, text: String) {
        switch record.outcome {
        case .answered(let d):
            (record.direction == .outgoing ? "arrow.up.right" : "arrow.down.left", .secondary, CallClock.format(d))
        case .missed: ("phone.arrow.down.left", theme.red, localizer.string(.recentsOutcomeMissed))
        case .declined: ("phone.down", theme.amber, localizer.string(.recentsOutcomeDeclined))
        case .cancelled: ("arrow.up.right", .secondary, localizer.string(.recentsOutcomeCancelled))
        case .failed(let why): ("exclamationmark.triangle", theme.amber, why)
        }
    }

    var body: some View {
        let peer = Peer(record.peer)
        Button(action: redial) {
            HStack(spacing: DesignTokens.Spacing.sm) {
                Image(systemName: look.symbol).font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(look.tint).frame(width: 16)
                VStack(alignment: .leading, spacing: 0) {
                    Text(peer.name).font(.system(size: 12.5, weight: .medium))
                        .foregroundStyle(record.outcome == .missed ? theme.red : .primary).lineLimit(1)
                    Text("\(look.text) · \(record.startedAt.formatted(date: .omitted, time: .shortened))")
                        .font(.system(size: 10.5)).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 0)
                Image(systemName: record.video ? "video.fill" : "phone.fill")
                    .font(.system(size: 11)).foregroundStyle(hovering && canCall ? theme.green : Color.secondary.opacity(0.45))
            }
            .padding(.horizontal, DesignTokens.Spacing.sm).padding(.vertical, 5)
            .background(hovering ? theme.cardHover : .clear, in: RoundedRectangle(cornerRadius: DesignTokens.Radius.sm))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!canCall)
        .onHover { hovering = $0 }
        .help(localizer.string(.recentsCallAgainHelp, peer.name))
        .accessibilityLabel(localizer.string(.recentsRowAccessibility, peer.name, look.text))
    }
}
