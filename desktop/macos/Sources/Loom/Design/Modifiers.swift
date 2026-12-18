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

    /// The text without a first line that repeats one of `titles` shown above it: a leading copy of a title, up to and
    /// including the ":" or "," after it, is dropped and the rest starts with a capital; with fewer than three words
    /// left the line goes. A copy may name a repo in full where the title shortens it ("certping-pki-cert-manager#703"
    /// for "cert-manager#703"). Nil when nothing is left.
    func withoutLeading(_ titles: String...) -> String? {
        var paragraphs = trimmed.components(separatedBy: "\n\n")
        guard let first = paragraphs.first else { return nil }
        func words(_ text: Substring) -> [String] { text.split(whereSeparator: \.isWhitespace).map { $0.lowercased() } }
        func copies(_ head: Substring, _ title: String) -> Bool {
            let said = words(head), named = words(Substring(title.trimmed))
            return !named.isEmpty && said.count == named.count && zip(said, named).allSatisfy { $0 == $1 || $0.hasSuffix("-" + $1) }
        }
        let cut = first.firstIndex { $0 == ":" || $0 == "," } ?? first.endIndex
        if titles.contains(where: { copies(first[..<cut], $0) }) {
            let rest = cut < first.endIndex ? String(first[first.index(after: cut)...]).trimmed : ""
            if words(Substring(rest)).count < 3 {
                paragraphs.removeFirst()
            } else {
                paragraphs[0] = rest.prefix(1).uppercased() + rest.dropFirst()
            }
        }
        return paragraphs.joined(separator: "\n\n").trimmed.nilIfEmpty
    }
}
