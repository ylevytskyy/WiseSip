import SwiftUI
import WiseSip
import WiseSipDemoKit

/// A tile for each active call, once two or more have video: the far end's own picture, its caller, its account and
/// what the Bridge does with it. The focus call's tile has a ring. Held and audio calls show the avatar.
struct CallTilesView: View {
    @Bindable var model: PhoneModel

    private static let gap: CGFloat = 10
    private static let aspect: CGFloat = 4.0 / 3.0

    var body: some View {
        let rows = model.tileRows
        GeometryReader { geo in
            let layout = Self.layout(count: rows.count, in: geo.size)
            VStack(spacing: Self.gap) {
                ForEach(Array(stride(from: 0, to: rows.count, by: layout.columns)), id: \.self) { start in
                    HStack(spacing: Self.gap) {
                        ForEach(rows[start..<min(start + layout.columns, rows.count)]) { row in
                            CallTile(
                                row: row, media: model.media[row.id], isFocus: row.id == model.board.focus?.id
                            )
                            .frame(width: layout.tile.width, height: layout.tile.height)
                        }
                    }
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
    }

    /// The number of columns that gives the biggest 4:3 tiles in `size`, and the tile. A column count with at most a tenth
    /// smaller tiles and fewer empty places wins (four tiles are two by two, not three and one).
    static func layout(count: Int, in size: CGSize) -> (columns: Int, tile: CGSize) {
        guard count > 0, size.width > 0, size.height > 0 else { return (1, CGSize(width: 1, height: 1)) }
        let options = (1...count).map { columns -> (columns: Int, fitted: CGFloat, empty: Int) in
            let rows = (count + columns - 1) / columns
            let width = (size.width - gap * CGFloat(columns - 1)) / CGFloat(columns)
            let height = (size.height - gap * CGFloat(rows - 1)) / CGFloat(rows)
            return (columns, min(width, height * aspect), rows * columns - count)
        }
        let biggest = options.map(\.fitted).max() ?? 1
        let pick = options.filter { $0.fitted >= biggest * 0.9 }.min { ($0.empty, $0.columns) < ($1.empty, $1.columns) }!
        return (pick.columns, CGSize(width: max(1, pick.fitted.rounded(.down)), height: max(1, (pick.fitted / aspect).rounded(.down))))
    }
}

private struct CallTile: View {
    let row: CallRow
    let media: CallMedia?
    let isFocus: Bool
    @Environment(\.theme) private var theme
    @Environment(Localizer.self) private var localizer

    private var shown: CGImage? {
        guard row.video, row.mode != .held, !row.remoteHeld else { return nil }
        return media?.picture
    }

    var body: some View {
        let peer = Peer(row.peer)
        let chip = row.statusChip(theme)
        GeometryReader { geo in
            ZStack {
                Color.black.opacity(0.55)
                if let shown {
                    Image(decorative: shown, scale: 1).resizable().aspectRatio(contentMode: .fit)
                } else {
                    Avatar(peer: peer, size: max(28, min(geo.size.width, geo.size.height) * 0.38))
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
            .overlay(alignment: .bottomLeading) {
                VStack(alignment: .leading, spacing: 1) {
                    Text(peer.name).font(.system(size: 12, weight: .semibold)).foregroundStyle(.white).lineLimit(1)
                    Text(row.accountLabel).font(.system(size: 10)).foregroundStyle(.white.opacity(0.75)).lineLimit(1)
                }
                .padding(.horizontal, 8).padding(.vertical, 4)
                .background(.black.opacity(0.6), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                .padding(6)
            }
            .overlay(alignment: .topTrailing) {
                Chip(text: localizer.string(chip.0), tint: chip.1)
                    .padding(.horizontal, 7).padding(.vertical, 3)
                    .background(.black.opacity(0.8), in: Capsule())
                    .padding(6)
            }
            .overlay(alignment: .topLeading) {
                if isFocus {
                    Image(systemName: "star.fill").font(.system(size: 10, weight: .bold)).foregroundStyle(theme.cyan)
                        .padding(6).background(.black.opacity(0.6), in: Circle()).padding(6)
                }
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.Radius.md, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.Radius.md, style: .continuous)
                .stroke(isFocus ? theme.cyan : .white.opacity(0.18), lineWidth: isFocus ? 2.5 : 1)
        )
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(peer.name), \(row.accountLabel), \(localizer.string(chip.0))")
        .accessibilityAddTraits(isFocus ? .isSelected : [])
    }
}
