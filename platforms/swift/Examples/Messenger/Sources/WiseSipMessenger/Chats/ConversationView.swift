import MessengerKit
import SwiftData
import SwiftUI

/// The conversation of one account with one peer. A chat that does not exist yet is made by the first send, so
/// the screen works from the `ChatTarget` and reads the chat by account and peer.
struct ConversationView: View {
    let target: ChatTarget

    @Environment(AppModel.self) private var model
    @Environment(ScreenRoute.self) private var route
    @Environment(\.calendar) private var calendar
    @Query private var chats: [Chat]
    @State private var draft = ""
    private var trust: PeerTrust { model.chat.trust(user: target.user, peer: target.peer) }
    @State private var decisionFailed = false
    @State private var callFailed = false

    init(target: ChatTarget) {
        self.target = target
        let user = target.user, peer = target.peer
        _chats = Query(filter: #Predicate<Chat> { $0.accountUser == user && $0.peer == peer })
    }

    private var messages: [ChatMessage] { chats.first?.messages ?? [] }

    var body: some View {
        VStack(spacing: 0) {
            note
            ForEach(Array(Conversation.banners(for: trust).enumerated()), id: \.offset) { _, banner in
                bannerView(banner)
            }
            transcript
            Divider()
            Composer(text: $draft, limit: model.chat.textLimit(user: target.user), send: send)
        }
        .navigationTitle(Text(verbatim: chats.first?.title ?? target.peer))
        .toolbar {
            ToolbarItemGroup {
                Button { route.showsContact = true } label: {
                    Label { Text("conv.info", tableName: "Chats") } icon: { Image(systemName: "info.circle") }
                }
                Button { startCall(video: false) } label: {
                    Label { Text("conv.call.voice", tableName: "Chats") } icon: { Image(systemName: "phone") }
                }
                Button { startCall(video: true) } label: {
                    Label { Text("conv.call.video", tableName: "Chats") } icon: { Image(systemName: "video") }
                }
            }
        }
        .sheet(isPresented: Binding(get: { route.showsContact }, set: { route.showsContact = $0 })) {
            ContactInfoView(target: target)
        }
        .alert(Text("calls.failed.title", tableName: "Calls"), isPresented: $callFailed) {
            Button { } label: { Text("calls.ok", tableName: "Calls") }
        } message: {
            Text("calls.callback.failed", tableName: "Calls")
        }
        .onChange(of: messages.count, initial: true) { _, _ in
            if let chat = chats.first, chat.unread > 0 { model.chat.markRead(chat) }
        }
    }

    private var note: some View {
        Text(LocalizedStringKey(Conversation.note(for: messages).key), tableName: "Chats")
            .font(.caption).foregroundStyle(.secondary)
            .frame(maxWidth: .infinity).padding(.vertical, 4)
    }

    @ViewBuilder private func bannerView(_ banner: Conversation.Banner) -> some View {
        switch banner {
        case .none:
            EmptyView()
        case let .keyChanged(number):
            VStack(alignment: .leading, spacing: 6) {
                Label { Text("conv.keychange.title", tableName: "Chats") } icon: { Image(systemName: "exclamationmark.shield") }
                    .font(.subheadline.bold())
                Text("conv.keychange.number", tableName: "Chats").font(.caption).foregroundStyle(.secondary)
                Text(verbatim: number).font(.caption.monospaced()).textSelection(.enabled)
                if decisionFailed { Text("conv.keychange.failed", tableName: "Chats").font(.caption).foregroundStyle(.red) }
                if let note = Conversation.keyChangeNote(for: model.chat.keyChangeFailure(user: target.user, peer: target.peer)) {
                    LocalizedText(text: note).font(.caption).foregroundStyle(.red)
                }
                HStack {
                    Button { decide(accept: true) } label: { Text("conv.keychange.accept", tableName: "Chats") }
                    Button(role: .destructive) { decide(accept: false) } label: { Text("conv.keychange.reject", tableName: "Chats") }
                }
            }
            .padding(10).frame(maxWidth: .infinity, alignment: .leading).background(.yellow.opacity(0.2))
        }
    }

    private var transcript: some View {
        let groups = Conversation.groups(of: messages, calendar: calendar)
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 6) {
                    ForEach(groups, id: \.day) { group in
                        Text(group.day, format: .dateTime.day().month().year())
                            .font(.caption).foregroundStyle(.secondary).padding(.top, 8)
                        ForEach(group.items, id: \.message.localID) { item in
                            BubbleView(item: item) { retry(item.message) }.id(item.message.localID)
                        }
                    }
                }
                .padding(.horizontal, 10)
            }
            .onChange(of: messages.count, initial: true) {
                if let last = groups.last?.items.last { proxy.scrollTo(last.message.localID, anchor: .bottom) }
            }
        }
    }

    private func send() {
        let text = draft
        guard ComposerState(text: text).canSend else { return }
        draft = ""
        let user = target.user, peer = target.peer
        Task { await model.chat.send(text, to: peer, from: user) }
    }

    private func startCall(video: Bool) {
        let user = target.user, peer = target.peer
        Task {
            do { try await model.callCenter.call(peer, from: user, video: video) } catch { callFailed = true }
        }
    }

    private func retry(_ message: ChatMessage) { Task { await model.chat.retry(message) } }

    private func decide(accept: Bool) {
        let user = target.user, peer = target.peer
        Task {
            do {
                if accept { try await model.chat.acceptKeyChange(user: user, peer: peer) }
                else { try await model.chat.rejectKeyChange(user: user, peer: peer) }
                decisionFailed = false
            } catch { decisionFailed = true }
        }
    }
}

private struct BubbleView: View {
    let item: Conversation.Item
    let retry: () -> Void

    private var message: ChatMessage { item.message }

    var body: some View {
        HStack {
            if item.side == .trailing { Spacer(minLength: 40) }
            VStack(alignment: item.side == .trailing ? .trailing : .leading, spacing: 2) {
                content
                    .padding(.horizontal, 12).padding(.vertical, 8)
                    .background(background, in: RoundedRectangle(cornerRadius: 16))
                if Conversation.showsUnencryptedMark(message) {
                    Label { Text("conv.unencrypted", tableName: "Chats") } icon: { Image(systemName: "lock.open") }
                        .font(.caption2).foregroundStyle(.orange)
                }
                footer
            }
            if item.side == .leading { Spacer(minLength: 40) }
        }
    }

    @ViewBuilder private var content: some View {
        switch Conversation.text(of: message) {
        case let .key(key): Text(LocalizedStringKey(key), tableName: "Chats").italic().foregroundStyle(.secondary)
        case let .raw(text): Text(verbatim: text).foregroundStyle(message.outgoing ? Color.white : Color.primary)
        case let .keyCount(key, count):
            Text(verbatim: String(format: String(localized: String.LocalizationValue(key), table: "Chats"), count))
                .italic().foregroundStyle(.secondary)
        }
    }

    private var background: Color {
        if message.isSystem { return Color.gray.opacity(0.15) }
        return message.outgoing ? Color.accentColor : Color.gray.opacity(0.2)
    }

    @ViewBuilder private var footer: some View {
        HStack(spacing: 4) {
            Text(message.date, style: .time)
            if let mark = Conversation.mark(for: message) { markView(mark) }
        }
        .font(.caption2).foregroundStyle(.secondary)
        if let failure = Conversation.failure(of: message) {
            LocalizedText(text: failure).font(.caption2).foregroundStyle(.red)
        }
        if Conversation.offersRetry(message) {
            Button(action: retry) { Text("conv.retry", tableName: "Chats") }.font(.caption)
        }
    }

    @ViewBuilder private func markView(_ mark: Conversation.Mark) -> some View {
        switch mark {
        case .clock: Image(systemName: "clock")
        case .oneTick: Image(systemName: "checkmark")
        case .twoTicks: Image(systemName: "checkmark.circle")
        case .warning: Image(systemName: "exclamationmark.triangle").foregroundStyle(.red)
        }
    }
}

/// A `Conversation.Text`: a Chats table key is localised, a raw text is shown as it is.
private struct LocalizedText: View {
    let text: Conversation.Text

    var body: some View {
        switch text {
        case let .key(key): Text(LocalizedStringKey(key), tableName: "Chats")
        case let .raw(raw): Text(verbatim: raw)
        case let .keyCount(key, count):
            Text(verbatim: String(format: String(localized: String.LocalizationValue(key), table: "Chats"), count))
        }
    }
}
