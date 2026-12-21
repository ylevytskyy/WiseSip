import SwiftUI
import WiseSip
import WiseSipDemoKit

extension CallBoard {
    /// The first call that rings, on whichever account.
    var ringing: CallRow? { rows.first { $0.phase == .incoming } }
}

extension ThemePalette {
    /// Text on the stage and on the glass over it: light on the dark stage, dark on the light one. The system's `.primary`
    /// and `.secondary` come out black in a bitmap capture of a window, so these are explicit.
    var stageText: Color { self == .dark ? Color.white.opacity(0.95) : Color.black.opacity(0.88) }
    var stageSecondaryText: Color { self == .dark ? Color.white.opacity(0.62) : Color.black.opacity(0.58) }
}

extension CallRow {
    /// The words and colour of this call's chip: what it is doing, and what the Bridge does with its audio.
    func statusChip(_ theme: ThemePalette) -> (L10n, Color) {
        switch phase {
        case .dialing: (.callsStatusDialing, theme.cyan)
        case .ringingOut: (.callsStatusRinging, theme.cyan)
        case .incoming: (.callsStatusIncoming, theme.green)
        case .active:
            if mode == .held { (.callsModeHeld, theme.amber) }
            else if remoteHeld { (.callsStatusRemoteHeld, theme.amber) }
            else if mode == .merged { (.callsModeMerged, theme.violet) }
            else { (.callsModePrivate, theme.green) }
        }
    }
}

/// Every account's call, one card each, with the buttons that call allows.
struct CallListView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(spacing: DesignTokens.Spacing.sm) {
            if model.board.canMerge {
                Button {
                    model.merge()
                } label: {
                    Label(localizer.string(.callsActionMerge), systemImage: "arrow.triangle.merge")
                        .font(.system(size: 12.5, weight: .semibold))
                }
                .buttonStyle(.bordered).controlSize(.regular)
                .tint(theme.cyan)
            }
            ForEach(model.board.rows) { row in
                CallRowView(model: model, row: row)
            }
        }
        .frame(maxWidth: 560)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(localizer.string(.callsTitle))
    }
}

private struct CallRowView: View {
    @Bindable var model: PhoneModel
    let row: CallRow
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    private var chip: (L10n, Color) { row.statusChip(theme) }

    var body: some View {
        let peer = Peer(row.peer)
        HStack(spacing: DesignTokens.Spacing.md) {
            Avatar(peer: peer, size: 36)
            VStack(alignment: .leading, spacing: 2) {
                Text(peer.name).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(theme.stageText).lineLimit(1)
                HStack(spacing: 6) {
                    Text(row.accountLabel).font(DesignTokens.Typography.caption).foregroundStyle(theme.stageSecondaryText).lineLimit(1)
                    if let since = row.answeredAt {
                        TimelineView(.periodic(from: since, by: 1)) { context in
                            Text(CallClock.format(context.date.timeIntervalSince(since)))
                                .font(DesignTokens.Typography.caption).monospacedDigit().foregroundStyle(theme.stageSecondaryText)
                        }
                    }
                }
            }
            Spacer(minLength: DesignTokens.Spacing.sm)
            Chip(text: localizer.string(chip.0), tint: chip.1)
            ForEach(model.board.actions(for: row.id), id: \.self) { action in
                button(action)
            }
        }
        .padding(DesignTokens.Spacing.md)
        .glass(in: RoundedRectangle(cornerRadius: DesignTokens.Radius.md, style: .continuous))
        .accessibilityElement(children: .contain)
    }

    private func button(_ action: CallAction) -> some View {
        let (symbol, key, tint): (String, L10n, Color?) = switch action {
        case .answer: ("phone.fill", .stageIncomingAnswer, theme.green)
        case .decline: ("phone.down.fill", .stageIncomingDecline, theme.red)
        case .hold: ("pause.fill", .stageControlHold, nil)
        case .resume: ("play.fill", .stageControlResume, nil)
        case .split: ("arrow.triangle.branch", .callsActionSplit, nil)
        case .hangUp: ("phone.down.fill", row.phase == .active ? .stageControlEnd : .stageControlCancel, theme.red)
        }
        return Button {
            perform(action)
        } label: {
            Label(localizer.string(key), systemImage: symbol).font(.system(size: 11.5, weight: .semibold))
        }
        .buttonStyle(.bordered).controlSize(.small)
        .tint(tint)
        .help(localizer.string(key))
    }

    private func perform(_ action: CallAction) {
        switch action {
        case .answer: model.answer(row.id, video: row.video)
        case .decline: model.reject(row.id)
        case .hold: model.hold(row.id)
        case .resume: model.resume(row.id)
        case .split: model.split(row.id)
        case .hangUp: model.hangUp(row.id)
        }
    }
}
