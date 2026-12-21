import Charts
import SwiftUI
import WiseSip
import WiseSipDemoKit

/// The right panel: the running call in numbers, and everything the phone reported.
struct InspectorView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.Spacing.md) {
            Text(localizer.string(.inspectorCallQuality)).font(.system(size: 13, weight: .semibold))
                .padding(.top, Theme.titleBarInset - 26)
            if model.isCallActive {
                StatsPanel(stats: model.stats, history: model.statsHistory, video: model.activeVideo)
            } else {
                MediaCard(tone: model.useSyntheticSource)
            }
            EventLogView(model: model)
        }
        .padding(.horizontal, 14).padding(.bottom, DesignTokens.Spacing.md).padding(.top, 14)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(theme.panel)
    }
}

/// No call: what a call would carry.
struct MediaCard: View {
    let tone: Bool
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.Spacing.sm) {
            row("video.fill", theme.cyan, localizer.string(.inspectorMediaVideo), "H.264 · 640×480 · 15 fps")
            row("waveform", theme.violet, localizer.string(.inspectorMediaAudio), "G.711 · 8 kHz")
            row(
                tone ? "square.grid.3x3.fill" : "camera.fill",
                theme.green,
                localizer.string(.inspectorMediaSource),
                localizer.string(tone ? .inspectorMediaSourceSynthetic : .inspectorMediaSourceDevices)
            )
            Text(localizer.string(.inspectorMediaIdleNote))
                .font(.system(size: 10.5)).foregroundStyle(.tertiary).padding(.top, 2)
        }
        .padding(DesignTokens.Spacing.md)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card()
    }

    private func row(_ symbol: String, _ tint: Color, _ name: String, _ value: String) -> some View {
        HStack(spacing: DesignTokens.Spacing.sm) {
            Image(systemName: symbol).font(.system(size: 10, weight: .bold)).foregroundStyle(tint)
                .frame(width: 22, height: 22).background(tint.opacity(0.15), in: RoundedRectangle(cornerRadius: 6))
            Text(name).font(.system(size: 11.5)).foregroundStyle(.secondary)
            Spacer(minLength: DesignTokens.Spacing.xxs)
            Text(value).font(.system(size: 11.5, weight: .medium)).lineLimit(1)
        }
        .accessibilityElement(children: .combine)
    }
}

struct StatsPanel: View {
    let stats: CallStats?
    let history: StatsHistory
    let video: Bool
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        let r = history.latest
        VStack(spacing: DesignTokens.Spacing.sm) {
            if video {
                HStack(spacing: DesignTokens.Spacing.sm) {
                    SparkTile(
                        title: localizer.string(.inspectorStatVideoOut),
                        value: r.map { String(format: "%.0f", $0.videoKbitOut) } ?? "–",
                        unit: localizer.string(.inspectorUnitKbitPerSec),
                        tint: theme.cyan,
                        series: [history.rates.map { ($0.second, $0.videoKbitOut) }])
                    SparkTile(
                        title: localizer.string(.inspectorStatFramesInOut),
                        value: r.map { String(format: "%.0f · %.0f", $0.fpsIn, $0.fpsOut) } ?? "–",
                        unit: localizer.string(.inspectorUnitFps),
                        tint: theme.violet,
                        series: [history.rates.map { ($0.second, $0.fpsIn) }, history.rates.map { ($0.second, $0.fpsOut) }])
                }
            }
            HStack(spacing: DesignTokens.Spacing.sm) {
                SparkTile(
                    title: localizer.string(.inspectorStatAudioIn),
                    value: r.map { String(format: "%.0f", $0.audioPacketsIn) } ?? "–",
                    unit: localizer.string(.inspectorUnitPktPerSec),
                    tint: theme.green,
                    series: [history.rates.map { ($0.second, $0.audioPacketsIn) }])
                SparkTile(
                    title: localizer.string(.inspectorStatAudioLoss),
                    value: history.totalLossPercent.map { String(format: "%.1f", $0) } ?? "–",
                    unit: localizer.string(.inspectorUnitPercent),
                    tint: (history.totalLossPercent ?? 0) > 2 ? theme.red : theme.amber,
                    series: [history.rates.map { ($0.second, $0.lossPercent) }])
            }
            if let s = stats {
                VStack(spacing: DesignTokens.Spacing.xxs) {
                    counter(
                        localizer.string(.inspectorCounterAudioPackets),
                        "↑ \(s.audioRtpSent)",
                        "↓ \(s.audioRtpReceived)",
                        localizer.string(.inspectorCounterLost, Int64(s.audioRtpLost))
                    )
                    if video {
                        counter(
                            localizer.string(.inspectorCounterVideoPackets),
                            "↑ \(s.videoRtpSent)",
                            "↓ \(s.videoRtpReceived)"
                        )
                        counter(
                            localizer.string(.inspectorCounterPictures),
                            localizer.string(.inspectorCounterEnc, Int64(s.videoFramesEncoded)),
                            localizer.string(.inspectorCounterDec, Int64(s.videoFramesDecoded))
                        )
                        counter(
                            localizer.string(.inspectorCounterKeyframesPli),
                            localizer.string(.inspectorCounterKey, Int64(s.videoKeyframesSent)),
                            "↑ \(s.videoPliSent)",
                            "↓ \(s.videoPliReceived)"
                        )
                        counter(
                            localizer.string(.inspectorCounterVideoSent),
                            ByteCountFormatter.string(fromByteCount: Int64(s.videoBytesSent), countStyle: .binary)
                        )
                    }
                }
                .padding(10)
                .card()
            }
        }
    }

    private func counter(_ name: String, _ values: String...) -> some View {
        HStack(spacing: DesignTokens.Spacing.sm) {
            Text(name).foregroundStyle(.secondary)
            Spacer(minLength: DesignTokens.Spacing.xxs)
            ForEach(values, id: \.self) { Text($0).monospacedDigit().fontWeight(.medium) }
        }
        .font(.system(size: 10.5))
        .lineLimit(1)
        .accessibilityElement(children: .combine)
    }
}

/// One figure with the last minute of it drawn underneath.
struct SparkTile: View {
    let title: String
    let value: String
    let unit: String
    let tint: Color
    /// One line per series; the first is filled.
    let series: [[(Double, Double)]]

    /// The seconds the chart spans: what there is, at least five of them.
    private var window: ClosedRange<Double> {
        let xs = series.flatMap { $0.map(\.0) }
        guard let first = xs.min(), let last = xs.max() else { return 0...5 }
        return first...max(last, first + 5)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.system(size: 10, weight: .medium)).foregroundStyle(.secondary).lineLimit(1)
            HStack(alignment: .firstTextBaseline, spacing: 3) {
                Text(value).font(.system(size: 17, weight: .semibold, design: .rounded)).monospacedDigit()
                    .contentTransition(.numericText())
                Text(unit).font(.system(size: 9.5, weight: .medium)).foregroundStyle(.secondary)
            }
            .lineLimit(1).minimumScaleFactor(0.7)
            Chart {
                ForEach(Array(series.enumerated()), id: \.offset) { index, points in
                    ForEach(points, id: \.0) { p in
                        if index == 0 {
                            AreaMark(x: .value("s", p.0), y: .value(title, p.1), series: .value("n", index))
                                .foregroundStyle(LinearGradient(colors: [tint.opacity(0.35), tint.opacity(0)], startPoint: .top, endPoint: .bottom))
                                .interpolationMethod(.monotone)
                        }
                        LineMark(x: .value("s", p.0), y: .value(title, p.1), series: .value("n", index))
                            .foregroundStyle(index == 0 ? tint : Color.secondary.opacity(0.65))
                            .lineStyle(StrokeStyle(lineWidth: 1.5, lineCap: .round, dash: index == 0 ? [] : [3, 3]))
                            .interpolationMethod(.monotone)
                    }
                }
            }
            .chartXAxis(.hidden).chartYAxis(.hidden).chartLegend(.hidden)
            .chartXScale(domain: window)
            .chartYScale(domain: .automatic(includesZero: true))
            .frame(height: 30)
            .accessibilityHidden(true)
        }
        .padding(.horizontal, 10).padding(.top, DesignTokens.Spacing.sm).padding(.bottom, DesignTokens.Spacing.xs)
        .frame(maxWidth: .infinity, alignment: .leading)
        .card()
        .animation(.default, value: value)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(title): \(value) \(unit)")
    }
}

struct EventLogView: View {
    @Bindable var model: PhoneModel
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    var body: some View {
        VStack(alignment: .leading, spacing: DesignTokens.Spacing.xs) {
            HStack(spacing: DesignTokens.Spacing.xs) {
                Text(localizer.string(.inspectorEventsTitle)).font(.system(size: 13, weight: .semibold))
                Text("\(model.logEntries.count)").font(.system(size: 10, weight: .semibold)).monospacedDigit()
                    .padding(.horizontal, DesignTokens.Spacing.xs).padding(.vertical, 1.5)
                    .background(theme.controlFill, in: Capsule())
                Spacer()
                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(model.logText, forType: .string)
                } label: { Image(systemName: "doc.on.doc") }
                    .help(localizer.string(.inspectorCopyEvents))
                    .accessibilityLabel(localizer.string(.inspectorCopyEvents))
                Button { model.clearLog() } label: { Image(systemName: "trash") }
                    .help(localizer.string(.inspectorClearEvents))
                    .accessibilityLabel(localizer.string(.inspectorClearEvents))
            }
            .buttonStyle(.borderless).controlSize(.small)
            .disabled(model.logEntries.isEmpty)

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 7) {
                        ForEach(model.logEntries) { entry in
                            LogRow(entry: entry).id(entry.id)
                        }
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .onChange(of: model.logEntries.last?.id) { _, id in
                    if let id { withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(id, anchor: .bottom) } }
                }
            }
            .frame(maxHeight: .infinity)
            .background(theme.input, in: RoundedRectangle(cornerRadius: DesignTokens.Radius.md, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: DesignTokens.Radius.md, style: .continuous).stroke(theme.hairline))
        }
        .frame(maxHeight: .infinity)
    }
}

struct LogRow: View {
    let entry: LogEntry
    @Environment(\.theme) private var theme

    private var look: (String, Color) {
        switch entry.kind {
        case .info: ("circle.fill", .gray)
        case .registration: ("antenna.radiowaves.left.and.right", theme.green)
        case .call: ("phone.fill", theme.cyan)
        case .hold: ("pause.fill", theme.amber)
        case .warning: ("exclamationmark.triangle.fill", theme.amber)
        case .error: ("xmark.octagon.fill", theme.red)
        }
    }

    /// A report line is long: the event's words stay, its counters go to the call report.
    private var text: String {
        guard let cut = entry.text.range(of: ": ENDED ") else { return entry.text }
        return String(entry.text[..<cut.lowerBound])
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Image(systemName: look.0).font(.system(size: entry.kind == .info ? 5 : 9, weight: .bold))
                .foregroundStyle(look.1).frame(width: 12)
            VStack(alignment: .leading, spacing: 0) {
                Text(text).font(.system(size: 11.5)).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                Text(PhoneModel.time(entry.date)).font(.system(size: 9.5, design: .monospaced)).foregroundStyle(.tertiary)
            }
        }
        .accessibilityElement(children: .combine)
    }
}
