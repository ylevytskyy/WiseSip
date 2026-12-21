import MessengerKit
import SwiftData
import SwiftUI

/// The call log, newest first. A row calls the peer back from the same account with the same kind of call.
struct CallHistoryView: View {
    @Environment(AppModel.self) private var model
    @Query(sort: \CallRecord.start, order: .reverse) private var records: [CallRecord]
    /// The chats hold the peers' names.
    @Query private var chats: [Chat]
    @State private var failed = false

    var body: some View {
        content
            .navigationTitle(Text("tab.calls", tableName: "Common"))
            .alert(Text("calls.failed.title", tableName: "Calls"), isPresented: $failed) {
                Button { } label: { Text("calls.ok", tableName: "Calls") }
            } message: {
                Text("calls.callback.failed", tableName: "Calls")
            }
    }

    @ViewBuilder private var content: some View {
        if records.isEmpty {
            ContentUnavailableView {
                Label { Text("calls.empty", tableName: "Calls") } icon: { Image(systemName: "phone") }
            } description: {
                Text("calls.empty.hint", tableName: "Calls")
            }
        } else {
            List(records) { record in
                Button { callBack(record) } label: { CallRow(record: record, title: record.title(in: chats)) }
                    .buttonStyle(.plain)
                    .accessibilityHint(Text("calls.callback", tableName: "Calls"))
                    .swipeActions {
                        Button { callBack(record) } label: {
                            Label { Text("calls.callback", tableName: "Calls") } icon: { Image(systemName: "phone.arrow.right") }
                        }
                        .tint(.green)
                    }
            }
        }
    }

    private func callBack(_ record: CallRecord) {
        Task {
            do { try await model.callCenter.callBack(record) } catch { failed = true }
        }
    }
}

private struct CallRow: View {
    let record: CallRecord
    let title: String

    private var directionKey: LocalizedStringKey {
        switch record.direction {
        case .incoming: "calls.incoming"
        case .outgoing: "calls.outgoing"
        case .missed: "calls.missed"
        }
    }

    private var symbol: String {
        switch record.direction {
        case .incoming: "phone.arrow.down.left"
        case .outgoing: "phone.arrow.up.right"
        case .missed: "phone.down"
        }
    }

    var body: some View {
        HStack {
            Image(systemName: symbol).foregroundStyle(record.direction == .missed ? Color.red : Color.secondary)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: title).font(.headline).lineLimit(1)
                    .foregroundStyle(record.direction == .missed ? Color.red : Color.primary)
                HStack(spacing: 4) {
                    Text(directionKey, tableName: "Calls")
                    Text(verbatim: "·")
                    Text(record.video ? "calls.video" : "calls.voice", tableName: "Calls")
                    if record.duration > 0 {
                        Text(verbatim: "·")
                        Text(verbatim: CallCenter.durationText(record.duration)).monospacedDigit()
                    }
                }
                .font(.subheadline).foregroundStyle(.secondary)
            }
            Spacer()
            Text(record.start, format: .dateTime.day().month().hour().minute())
                .font(.caption).foregroundStyle(.secondary)
            Image(systemName: record.video ? "video" : "phone").foregroundStyle(.secondary)
        }
        .contentShape(Rectangle())
    }
}
