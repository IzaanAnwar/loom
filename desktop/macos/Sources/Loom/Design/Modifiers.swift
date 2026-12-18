import SwiftUI

extension Text {
    /// One line that fades out at the end when it is longer than its room, instead of ending in "…".
    func fadesOut() -> some View {
        lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
            .clipped()
            .mask {
                HStack(spacing: 0) {
                    Rectangle()
                    LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: 22)
                }
            }
    }
}

extension View {
    /// Off while `why` holds a reason, which its tooltip then gives.
    @ViewBuilder
    func off(_ why: String?) -> some View {
        if let why { disabled(true).help(why) } else { self }
    }
}

extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
