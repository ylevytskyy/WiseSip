import SwiftUI
import WiseSip
import WiseSipDemoKit
import WiseSipUI

/// The middle of the window: the far end's picture, or what the phone is doing instead.
struct StageView: View {
    @Bindable var model: PhoneModel
    @Environment(Localizer.self) private var localizer

    private var showsVideo: Bool {
        model.isCallActive && model.activeVideo && model.hasRemotePicture && !model.showsTiles
    }

    var body: some View {
        ZStack {
            Backdrop()
            VideoView(renderer: model.remoteRenderer)
                .opacity(showsVideo ? 1 : 0)
                .overlay(Color.black.opacity(showsVideo && (model.isHeld || model.isRemoteHeld) ? 0.55 : 0))
                .accessibilityLabel(localizer.string(.stageRemoteVideoAccessibility))
                .accessibilityHidden(!showsVideo)

            if !model.showsTiles {
                centre.padding(.horizontal, DesignTokens.Spacing.xl).padding(.bottom, model.isCallIdle ? 0 : 90)
            }

            if model.isCallActive, !model.showsTiles {
                VStack(spacing: 0) {
                    CallHeader(model: model)
                    Spacer()
                    HStack(alignment: .bottom) {
                        Spacer()
                        if model.activeVideo { SelfView(model: model) }
                    }
                    .padding(.bottom, 104)
                }
                .padding(14)
            }

            if model.showsTiles {
                // The list above, a tile for each call below it, and the buttons' height left at the bottom.
                VStack(spacing: DesignTokens.Spacing.md) {
                    CallListView(model: model).padding(.top, 52)
                    CallTilesView(model: model)
                    Color.clear.frame(height: 92)
                }
                .padding(14)
            } else if !model.board.rows.isEmpty {
                VStack {
                    CallListView(model: model).padding(.top, 52)
                    Spacer()
                }
                .padding(14)
            }

            VStack(spacing: 10) {
                PanelToggles(model: model)
                if let toast = model.toast {
                    Label(localizer.string(toast.key, arguments: toast.args), systemImage: toast.symbol)
                        .font(.system(size: 12.5, weight: .medium))
                        .padding(.horizontal, 14).padding(.vertical, 9)
                        .glass(in: Capsule())
                        .transition(.move(edge: .top).combined(with: .opacity))
                        .id(toast.id)
                }
                Spacer()
                if !model.isCallIdle, !isIncoming {
                    ControlBar(model: model)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .padding(14)
        }
        .clipped()
        .animation(.smooth(duration: 0.35), value: model.status.call)
        .animation(.smooth(duration: 0.3), value: model.toast)
        // VoiceOver reads a new toast as it appears (the Expo sample's toast is a polite live region).
        .onChange(of: model.toast) { _, toast in
            guard let toast else { return }
            AccessibilityNotification.Announcement(localizer.string(toast.key, arguments: toast.args)).post()
        }
        .animation(.easeOut(duration: 0.4), value: showsVideo)
    }

    private var isIncoming: Bool { model.board.ringing != nil }

    @ViewBuilder private var centre: some View {
        switch model.status.call {
        case .idle:
            IdleHero(model: model)
        case .dialing, .ringingOut:
            PeerHero(
                peer: model.peer ?? Peer("?"), ringing: true, level: 0,
                caption: localizer.string(model.status.call == .ringingOut ? .stageRinging : .stageCalling))
        case .incoming:
            EmptyView()
        case .active(let video, let held, let remoteHeld):
            if held || remoteHeld {
                HoldNotice(local: held)
            } else if !video {
                PeerHero(
                    peer: model.peer ?? Peer("?"), ringing: false, level: model.remoteLevel,
                    caption: localizer.string(.stageAudioCall))
            } else if !model.hasRemotePicture {
                PeerHero(
                    peer: model.peer ?? Peer("?"), ringing: false, level: 0,
                    caption: localizer.string(.stageWaitingForVideo))
            }
        }
    }
}

/// Theme-adaptive stage backdrop with two soft lights of the brand's colours.
struct Backdrop: View {
    @Environment(\.theme) private var theme

    var body: some View {
        ZStack {
            theme.stage
            GeometryReader { geo in
                let d = max(geo.size.width, geo.size.height)
                Circle().fill(theme.violet.opacity(0.28)).frame(width: d * 0.7).blur(radius: d * 0.16)
                    .position(x: geo.size.width * 0.2, y: geo.size.height * 0.12)
                Circle().fill(theme.cyan.opacity(0.16)).frame(width: d * 0.6).blur(radius: d * 0.16)
                    .position(x: geo.size.width * 0.88, y: geo.size.height * 0.92)
            }
        }
        .accessibilityHidden(true)
    }
}

/// Buttons that show and hide the two side panels.
struct PanelToggles: View {
    @Bindable var model: PhoneModel
    @Environment(Localizer.self) private var localizer

    var body: some View {
        HStack {
            toggle("sidebar.left", localizer.string(.stageToggleDialerName), $model.showSidebar)
                .padding(.leading, model.showSidebar ? 0 : 68)
            Spacer()
            toggle("sidebar.right", localizer.string(.stageToggleInspectorName), $model.showInspector)
        }
    }

    private func toggle(_ symbol: String, _ name: String, _ on: Binding<Bool>) -> some View {
        Button {
            withAnimation(.smooth(duration: 0.3)) { on.wrappedValue.toggle() }
        } label: {
            Image(systemName: symbol).font(.system(size: 13, weight: .medium))
                .foregroundStyle(on.wrappedValue ? .primary : .secondary)
                .frame(width: 32, height: 28)
                .glass(in: RoundedRectangle(cornerRadius: DesignTokens.Radius.sm, style: .continuous))
        }
        .buttonStyle(PressStyle())
        .help(localizer.string(on.wrappedValue ? .stageToggleHideHelp : .stageToggleShowHelp, name.lowercased()))
        .accessibilityLabel(name)
        .accessibilityValue(localizer.string(on.wrappedValue ? .stageToggleShown : .stageToggleHidden))
    }
}

/// No call: what the phone can do, and how the last call went.
struct IdleHero: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer
    @State private var showReport = false

    var body: some View {
        VStack(spacing: 14) {
            BrandMark(size: 72)
            Text(localizer.string(model.isRegistered ? .stageIdleReadyTitle : .stageIdleUnregisteredTitle))
                .font(.system(size: 26, weight: .bold, design: .rounded))
                .multilineTextAlignment(.center)
            Text(localizer.string(model.isRegistered ? .stageIdleReadySubtitle : .stageIdleUnregisteredSubtitle))
                .font(.system(size: 14)).foregroundStyle(.secondary).multilineTextAlignment(.center)

            ViewThatFits(in: .horizontal) {
                HStack(spacing: DesignTokens.Spacing.xs) { codecChips; featureChips }
                VStack(spacing: DesignTokens.Spacing.xs) {
                    HStack(spacing: DesignTokens.Spacing.xs) { codecChips }
                    HStack(spacing: DesignTokens.Spacing.xs) { featureChips }
                }
            }
            .padding(.top, 2)

            if let last = model.history.records.first {
                LastCallCard(record: last, hasReport: reportIsOfLastCall) { showReport = true }
                    .padding(.top, 14)
                    .popover(isPresented: $showReport, arrowEdge: .bottom) {
                        ReportView(line: model.lastReport ?? "")
                    }
            }
        }
        .frame(maxWidth: 520)
    }

    @ViewBuilder private var codecChips: some View {
        Chip(text: localizer.string(.stageChipH264Video), symbol: "video.fill", tint: theme.cyan)
        Chip(text: localizer.string(.stageChipG711Audio), symbol: "waveform", tint: theme.violet)
    }

    @ViewBuilder private var featureChips: some View {
        Chip(text: localizer.string(.stageChipHold), symbol: "pause.fill")
        Chip(text: localizer.string(.stageChipDtmf), symbol: "circle.grid.3x3.fill")
        Chip(text: localizer.string(.stageChipTransport), symbol: "network")
    }

    private var reportIsOfLastCall: Bool {
        guard let last = model.history.records.first, model.lastReport != nil else { return false }
        if case .answered = last.outcome { return true }
        return false
    }
}

struct LastCallCard: View {
    let record: CallRecord
    let hasReport: Bool
    let showReport: () -> Void
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    private var summary: (String, String, Color) {
        switch record.outcome {
        case .answered(let d):
            (localizer.string(.stageLastCallEnded), localizer.string(.stageLastCallLasted, CallClock.format(d)), .secondary)
        case .missed:
            (localizer.string(.stageLastCallMissed), localizer.string(.stageLastCallMissedSubtitle), theme.red)
        case .declined:
            (localizer.string(.stageLastCallDeclined), localizer.string(.stageLastCallDeclinedSubtitle), theme.amber)
        case .cancelled:
            (localizer.string(.stageLastCallCancelled), localizer.string(.stageLastCallCancelledSubtitle), .secondary)
        case .failed(let why):
            (localizer.string(.stageLastCallFailed), why, theme.amber)
        }
    }

    var body: some View {
        let peer = Peer(record.peer)
        HStack(spacing: DesignTokens.Spacing.md) {
            Avatar(peer: peer, size: 40)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: DesignTokens.Spacing.xs) {
                    Text(summary.0).font(.system(size: 13, weight: .semibold)).foregroundStyle(summary.2 == .secondary ? .primary : summary.2)
                    Text("·").foregroundStyle(.tertiary)
                    Text(peer.name).font(.system(size: 13, weight: .medium)).lineLimit(1)
                }
                Text(summary.1).font(DesignTokens.Typography.caption).foregroundStyle(.secondary).lineLimit(2)
            }
            Spacer(minLength: DesignTokens.Spacing.sm)
            if hasReport {
                Button(localizer.string(.stageReportButton), systemImage: "list.bullet.rectangle", action: showReport)
                    .buttonStyle(.bordered).controlSize(.small)
                    .help(localizer.string(.stageReportHelp))
            }
        }
        .padding(DesignTokens.Spacing.md)
        .frame(maxWidth: 420)
        .glass(in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }
}

/// The Core's report line of a call, as a table.
struct ReportView: View {
    let line: String
    @Environment(Localizer.self) private var localizer

    private var fields: [(key: String, value: String)] {
        line.split(separator: " ").compactMap { part -> (key: String, value: String)? in
            let pair = part.split(separator: "=", maxSplits: 1)
            guard pair.count == 2 else { return nil }
            return (pair[0].replacingOccurrences(of: "_", with: " "), String(pair[1]))
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(localizer.string(.stageReportTitle)).font(DesignTokens.Typography.headline)
                Spacer()
                Button(localizer.string(.stageReportCopy), systemImage: "doc.on.doc") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(line, forType: .string)
                }
                .controlSize(.small)
            }
            ScrollView {
                LazyVGrid(columns: [GridItem(.flexible(), spacing: 18), GridItem(.flexible())], alignment: .leading, spacing: 5) {
                    ForEach(fields, id: \.key) { f in
                        HStack {
                            Text(f.key).foregroundStyle(.secondary).lineLimit(1)
                            Spacer(minLength: DesignTokens.Spacing.xs)
                            Text(f.value).monospacedDigit().fontWeight(.medium)
                        }
                        .font(.system(size: 11))
                    }
                }
            }
        }
        .padding(DesignTokens.Spacing.lg)
        .frame(width: 520, height: 360)
    }
}

/// The far end as a face: while it rings, in an audio call, and until its first picture.
struct PeerHero: View {
    let peer: Peer
    let ringing: Bool
    /// How loud the far end is, 0 to 1; draws a halo.
    let level: Double
    let caption: String
    @Environment(\.theme) private var theme

    var body: some View {
        VStack(spacing: 14) {
            ZStack {
                if ringing { PulseRings(color: theme.cyan, size: 112) }
                Circle().fill(theme.green.opacity(0.35))
                    .frame(width: 112, height: 112)
                    .scaleEffect(1 + min(1, level * 2.2) * 0.38)
                    .blur(radius: 8)
                    .opacity(level > 0 ? 1 : 0)
                    .animation(.easeOut(duration: 0.12), value: level)
                Avatar(peer: peer, size: 112)
            }
            .frame(width: 220, height: 220)
            Text(peer.name).font(.system(size: 28, weight: .bold, design: .rounded)).lineLimit(1)
            if peer.address != peer.name {
                Text(peer.address).font(.system(size: 13)).foregroundStyle(.secondary).lineLimit(1)
            }
            Text(caption).font(.system(size: 14, weight: .medium)).foregroundStyle(.secondary)
        }
        .accessibilityElement(children: .combine)
    }
}

struct HoldNotice: View {
    /// We hold the call; false: the far end does.
    let local: Bool
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: "pause.circle.fill").font(.system(size: 52)).foregroundStyle(theme.amber)
            Text(localizer.string(local ? .stageHoldLocalTitle : .stageHoldRemoteTitle))
                .font(.system(size: 22, weight: .bold, design: .rounded))
            Text(localizer.string(local ? .stageHoldLocalSubtitle : .stageHoldRemoteSubtitle))
                .font(.system(size: 13)).foregroundStyle(.secondary)
        }
        .padding(.horizontal, 28).padding(.vertical, 22)
        .glass(in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .accessibilityElement(children: .combine)
    }
}

/// Over a running call: who, how long, and what the call carries.
struct CallHeader: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        HStack(spacing: 10) {
            Spacer().frame(width: model.showSidebar ? 40 : 108)
            if let peer = model.peer {
                HStack(spacing: 9) {
                    Avatar(peer: peer, size: 24)
                    Text(peer.name).font(.system(size: 13, weight: .semibold)).foregroundStyle(theme.stageText).lineLimit(1)
                        .frame(maxWidth: 160).fixedSize()
                    if let since = model.history.current?.answeredAt {
                        TimelineView(.periodic(from: since, by: 1)) { context in
                            Text(CallClock.format(context.date.timeIntervalSince(since)))
                                .font(.system(size: 13, weight: .medium)).monospacedDigit()
                                .foregroundStyle(theme.stageSecondaryText).fixedSize()
                        }
                    }
                    if model.isMuted {
                        Image(systemName: "mic.slash.fill").font(.system(size: 11, weight: .bold))
                            .foregroundStyle(theme.red).accessibilityLabel(localizer.string(.stageMutedAccessibility))
                    }
                    // The codecs give way first when the stage is narrow.
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: DesignTokens.Spacing.xs) {
                            if model.activeVideo { Chip(text: "H.264 · 640×480", tint: theme.cyan) }
                            Chip(text: "G.711", tint: theme.violet)
                        }
                        Color.clear.frame(width: 0, height: 0)
                    }
                }
                .padding(.leading, 5).padding(.trailing, 10).padding(.vertical, 5)
                .glass(in: Capsule())
                .accessibilityElement(children: .combine)
            }
            Spacer()
            Spacer().frame(width: 40)
        }
        .frame(height: 28)
    }
}

/// What this side sends, small, in the corner.
struct SelfView: View {
    @Bindable var model: PhoneModel
    @Environment(Localizer.self) private var localizer

    var body: some View {
        ZStack {
            Color(white: 0.1)
            if model.callIsSynthetic {
                placeholder("circle.grid.3x3.fill", localizer.string(.stageSelfTestPattern))
            } else if !model.isCameraEnabled {
                placeholder("video.slash.fill", localizer.string(.stageSelfCameraOff))
            } else {
                if let phone = model.livePhone { LocalPreviewView(phone) }
            }
        }
        .frame(width: 176, height: 132)
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.lg, style: .continuous))
        .overlay(alignment: .bottomLeading) {
            Text(localizer.string(.stageSelfYou)).font(.system(size: 10, weight: .semibold))
                .foregroundStyle(.white)
                .padding(.horizontal, 7).padding(.vertical, 3)
                .background(.black.opacity(0.55), in: Capsule())
                .padding(7)
        }
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.Radius.lg, style: .continuous).stroke(.white.opacity(0.22)))
        .shadow(color: .black.opacity(0.5), radius: 14, y: 6)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(localizer.string(.stageSelfAccessibility))
    }

    private func placeholder(_ symbol: String, _ text: String) -> some View {
        VStack(spacing: DesignTokens.Spacing.xs) {
            Image(systemName: symbol).font(.system(size: 20))
            Text(text).font(.system(size: 11, weight: .medium))
        }
        .foregroundStyle(.white.opacity(0.7))
    }
}

/// The call's buttons, floating at the bottom of the stage.
struct ControlBar: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer
    @State private var showKeypad = false

    var body: some View {
        let active = model.isCallActive
        HStack(alignment: .top, spacing: 14) {
            ControlButton(
                symbol: model.isMuted ? "mic.slash.fill" : "mic.fill",
                label: localizer.string(model.isMuted ? .stageControlUnmute : .stageControlMute),
                isOn: model.isMuted
            ) { model.isMuted.toggle() }
            if !active || model.activeVideo {
                ControlButton(
                    symbol: model.isCameraEnabled ? "video.fill" : "video.slash.fill",
                    label: localizer.string(model.isCameraEnabled ? .stageControlStopVideo : .stageControlStartVideo),
                    isOn: !model.isCameraEnabled
                ) { model.isCameraEnabled.toggle() }
            }
            ControlButton(
                symbol: model.isHeld ? "play.fill" : "pause.fill",
                label: localizer.string(model.isHeld ? .stageControlResume : .stageControlHold),
                isOn: model.isHeld
            ) { model.toggleHold() }
            .disabled(!active)
            ControlButton(
                symbol: "circle.grid.3x3.fill",
                label: localizer.string(.stageControlKeypad),
                isOn: showKeypad
            ) { showKeypad.toggle() }
                .disabled(!active)
                .popover(isPresented: $showKeypad, arrowEdge: .top) {
                    VStack(spacing: DesignTokens.Spacing.md) {
                        Text(model.sentDigits.isEmpty ? localizer.string(.stageControlSendTones) : model.sentDigits)
                            .font(.system(size: model.sentDigits.isEmpty ? 13 : 20, weight: .medium, design: .rounded))
                            .foregroundStyle(model.sentDigits.isEmpty ? .secondary : .primary)
                            .lineLimit(1).truncationMode(.head).frame(width: 190, height: 26)
                        KeypadView(keySize: 50) { model.sendDigit($0) }
                    }
                    .padding(DesignTokens.Spacing.lg)
                }
            Rectangle().fill(theme.hairline).frame(width: 1, height: 46)
            ControlButton(
                symbol: "phone.down.fill",
                label: localizer.string(active ? .stageControlEnd : .stageControlCancel),
                fill: theme.red,
                wide: true
            ) { model.hangUp() }
        }
        .padding(.horizontal, 18).padding(.top, DesignTokens.Spacing.md).padding(.bottom, 9)
        .glass(in: RoundedRectangle(cornerRadius: 26, style: .continuous))
        .shadow(color: .black.opacity(0.35), radius: 18, y: 8)
        .onChange(of: active) { if !active { showKeypad = false } }
    }
}

struct ControlButton: View {
    let symbol: String
    let label: String
    /// Drawn with inverted contrast when the switch is engaged.
    var isOn = false
    var fill: Color?
    var wide = false
    let action: () -> Void
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.theme) private var theme
    @Environment(\.colorScheme) private var colorScheme

    private var iconForeground: Color {
        if fill != nil { return .white }
        if isOn { return colorScheme == .light ? .white : .black }
        return .primary
    }

    private var pillBackground: Color {
        if let fill { return fill }
        if isOn { return colorScheme == .light ? Color.black.opacity(0.85) : .white }
        return theme.controlFill
    }

    var body: some View {
        Button(action: action) {
            VStack(spacing: 5) {
                Image(systemName: symbol)
                    .font(.system(size: 17, weight: .semibold))
                    .contentTransition(.symbolEffect(.replace))
                    .foregroundStyle(iconForeground)
                    .frame(width: wide ? 66 : 46, height: 46)
                    .background(pillBackground, in: Capsule())
                Text(label).font(.system(size: 10, weight: .medium)).foregroundStyle(theme.stageSecondaryText)
                    .lineLimit(1).fixedSize()
            }
            .frame(minWidth: 54)
            .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        .opacity(isEnabled ? 1 : 0.35)
        .help(label)
        .accessibilityLabel(label)
    }
}

/// A call rings: the whole window turns to it.
struct IncomingCallOverlay: View {
    @Bindable var model: PhoneModel
    let key: AccountKey
    let from: String
    /// The account that rings.
    let account: String
    let video: Bool
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        let peer = Peer(from)
        ZStack {
            Rectangle().fill(.ultraThinMaterial)
            theme.stage.opacity(0.35)
            VStack(spacing: DesignTokens.Spacing.md) {
                ZStack {
                    PulseRings(color: theme.green, size: 120)
                    Avatar(peer: peer, size: 120)
                }
                .frame(width: 240, height: 230)
                Text(peer.name).font(.system(size: 32, weight: .bold, design: .rounded)).lineLimit(1)
                if peer.address != peer.name {
                    Text(peer.address).font(.system(size: 14)).foregroundStyle(.secondary).lineLimit(1)
                }
                Text(localizer.string(.stageIncomingToAccount, account))
                    .font(.system(size: 13, weight: .medium)).foregroundStyle(.secondary).lineLimit(1)
                Label(
                    localizer.string(video ? .stageIncomingVideoCall : .stageIncomingAudioCall),
                    systemImage: video ? "video.fill" : "phone.fill"
                )
                    .font(.system(size: 14, weight: .medium)).foregroundStyle(.secondary)
                HStack(alignment: .top, spacing: 30) {
                    ControlButton(
                        symbol: "phone.down.fill",
                        label: localizer.string(.stageIncomingDecline),
                        fill: theme.red,
                        wide: true
                    ) { model.reject(key) }
                        .keyboardShortcut(.cancelAction)
                    ControlButton(
                        symbol: "phone.fill",
                        label: localizer.string(.stageIncomingAudioOnly),
                        fill: theme.green.opacity(0.65),
                        wide: true
                    ) {
                        model.answer(key, video: false)
                    }
                    ControlButton(
                        symbol: "video.fill",
                        label: localizer.string(.stageIncomingAnswer),
                        fill: theme.green,
                        wide: true
                    ) {
                        model.answer(key, video: true)
                    }
                    .keyboardShortcut(.defaultAction)
                }
                .padding(.top, 22)
            }
            .padding(40)
        }
        .ignoresSafeArea()
        .accessibilityAddTraits(.isModal)
    }
}
