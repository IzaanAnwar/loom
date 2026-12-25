import SwiftUI

/// A row that opens in place: its head, then what it holds under it. The two move as one piece, so what opens while
/// the row is still moving (another row closing above it) is laid out inside the row, not drawn at the place the row
/// is going to.
struct FoldRow<Head: View, Content: View>: View {
    let isOpen: Bool
    @ViewBuilder var head: () -> Head
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head()
            // Full width open or shut, so only its height moves: content never lays out narrow on the way in.
            VStack(alignment: .leading, spacing: 0) {
                if isOpen { content().transition(.opacity) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .clipped()
        }
        .geometryGroup()
    }
}
