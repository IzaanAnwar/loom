import AppKit
import SwiftUI

/// How markdown looks, one table for both layouts: text in a page (`MarkdownText`) and a document in the reader
/// (`MarkdownReader`), so a heading, a list or a code block reads the same in each.
nonisolated enum MarkdownStyle {
    /// The widest a line of text runs.
    static let measure: CGFloat = 720
    static let blockSpacing: CGFloat = 6
    static let listIndent: CGFloat = 16
    static let markerGap: CGFloat = 8
    static let codeSize: CGFloat = 12
    /// Code inside a line sits this much under the text around it, so its wider face reads the same size.
    static let inlineCodeStep: CGFloat = 1
    /// A task list's box, a little under the document's text.
    static let checkboxSize: CGFloat = 12.5
    /// A note where something can't be shown: a picture's alt text.
    static let noteSize: CGFloat = 12
    static let codeInset: CGFloat = 8
    static let quoteIndent: CGFloat = 12
    static let quoteBar: CGFloat = 3
    static let documentSize: CGFloat = 13.5
    static let documentLineSpacing: CGFloat = 4
    /// The reader's least room either side of its column, and above its first line.
    static let readerMargin: CGFloat = 32
    static let readerTop: CGFloat = 26

    /// A table: its head's type, the room in and around its cells.
    nonisolated enum Table {
        static let headSize: CGFloat = 11
        static let inset: CGFloat = 12
        static let columnGap: CGFloat = 16
        static let cellPadding: CGFloat = 6
    }

    /// A heading's size and weight, and the room above it: a document has a larger title and section heads, a
    /// message keeps them close to its text.
    static func heading(_ level: Int, inDocument: Bool) -> (size: CGFloat, weight: NSFont.Weight, above: CGFloat) {
        // In an ask, a note or a message a heading only names a part: it never outranks the title above the text.
        guard inDocument else { return (13, .semibold, 6) }
        switch level {
        case 1: return (22, .semibold, 4)
        case 2: return (17, .semibold, 14)
        default: return (15, .semibold, 14)
        }
    }

    /// The document's type in AppKit, for the reader: every font markdown sets is made here, from the sizes above.
    static func font(_ size: CGFloat, weight: NSFont.Weight = .regular) -> NSFont { .systemFont(ofSize: size, weight: weight) }
    static func codeFont(_ size: CGFloat = codeSize) -> NSFont { .monospacedSystemFont(ofSize: size, weight: .regular) }
    /// Code inside a line of `font`.
    static func inlineCode(in font: NSFont) -> NSFont { codeFont(font.pointSize - inlineCodeStep) }

    /// The same type in SwiftUI, for text in a page.
    static func text(_ size: CGFloat, weight: NSFont.Weight = .regular) -> Font { .system(size: size, weight: Font.Weight(weight)) }
    static var code: Font { .system(size: codeSize, design: .monospaced) }
}

private extension Font.Weight {
    nonisolated init(_ weight: NSFont.Weight) {
        switch weight {
        case .bold: self = .bold
        case .semibold: self = .semibold
        case .medium: self = .medium
        default: self = .regular
        }
    }
}
