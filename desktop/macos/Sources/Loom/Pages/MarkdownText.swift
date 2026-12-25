import SwiftUI

/// Markdown in a page: a message, an ask, an item's description. Headings, lists, quotes, tables, links and code,
/// selectable, its lines no wider than is comfortable to read. A whole document opens in `MarkdownReader` instead.
struct MarkdownText: View {
    let source: String
    init(_ source: String) { self.source = source }
    @Environment(\.reportsBlockFrames) private var reportsBlockFrames

    /// Texts up to this many bytes are parsed where they are shown. A longer one shows its start at once and is
    /// parsed whole, inline styles too, off the main thread. Either is laid out whole, as everything in a page is: a
    /// document long enough for that to matter opens in `MarkdownReader`, which lays out only what is on screen.
    static let parsedAtOnce = 2000
    /// A long text once it is parsed whole.
    @State private var whole: (source: String, blocks: [Markdown.Block])?

    var body: some View {
        let blocks = whole?.source == source ? whole?.blocks ?? [] : Self.shownAtOnce(source)
        VStack(alignment: .leading, spacing: MarkdownStyle.blockSpacing) { rows(blocks) }
        // Links in AppKit's link blue, which reads 4.5:1 where the accent may not.
        .tint(Ink.link)
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: source) {
            guard source.utf8.count > Self.parsedAtOnce, whole?.source != source else { return }
            whole = (source, await Self.parsedApart(source))
        }
    }

    private func rows(_ blocks: [Markdown.Block]) -> some View {
        ForEach(blocks.indices, id: \.self) { index in
            if reportsBlockFrames {
                block(blocks[index]).reportsBlockFrame(isProse: blocks[index].isProse)
            } else {
                block(blocks[index])
            }
        }
    }

    /// What shows at once: a short text, or a long one parsed before, whole; else the start of a long one, cut where
    /// `Markdown` may cut it, which is what the first screen holds. A long text with no cut that early (one long code
    /// block or paragraph) shows its first bytes until the whole is parsed: still its start, never megabytes parsed on
    /// the main thread.
    private static func shownAtOnce(_ source: String) -> [Markdown.Block] {
        guard source.utf8.count > parsedAtOnce, !Markdown.isParsed(source) else { return Markdown.blocks(source) }
        guard let end = Markdown.leadEnd(of: source, within: parsedAtOnce) else {
            return Markdown.blocks(String(source[..<source.utf8.index(source.startIndex, offsetBy: parsedAtOnce)]))
        }
        return Markdown.blocks(String(source[..<end]))
    }

    /// A long text parsed whole off the main thread, its inline styles too, so laying it out only measures.
    @concurrent static func parsedApart(_ source: String) async -> [Markdown.Block] {
        let blocks = Markdown.blocks(source)
        for block in blocks {
            switch block {
            case .heading(_, let text), .text(let text), .quote(let text), .item(let text, _, _): _ = Markdown.inline(text)
            case .table(let head, let rows): (head + rows.joined()).forEach { _ = Markdown.inline($0) }
            case .code, .rule: break
            }
        }
        return blocks
    }

    @ViewBuilder
    private func block(_ block: Markdown.Block) -> some View {
        switch block {
        case .item(let text, let marker, let level):
            HStack(alignment: .firstTextBaseline, spacing: MarkdownStyle.markerGap) {
                switch marker {
                case .bullet: Text("•").foregroundStyle(Ink.quiet)
                case .number(let number): Text("\(number).").monospacedDigit().foregroundStyle(Ink.quiet)
                case .box(let checked):
                    Image(systemName: checked ? "checkmark.square.fill" : "square")
                        .foregroundStyle(checked ? AnyShapeStyle(Ink.ok) : AnyShapeStyle(Ink.quiet))
                        .accessibilityLabel(checked ? "Done" : "Not done")
                }
                Text(Markdown.inline(text)).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, CGFloat(level) * MarkdownStyle.listIndent)
            .frame(maxWidth: MarkdownStyle.measure, alignment: .leading)
        case .heading(let level, let text):
            let style = MarkdownStyle.heading(level, inDocument: false)
            Text(Markdown.inline(text)).font(MarkdownStyle.text(style.size, weight: style.weight)).foregroundStyle(Ink.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, style.above)
                .accessibilityAddTraits(.isHeader)
        case .code(let text):
            ScrollView(.horizontal) {
                Text(text).font(MarkdownStyle.code).padding(MarkdownStyle.codeInset)
            }
            .background(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous).fill(Ink.fill))
            .overlay(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous).strokeBorder(Ink.line))
        case .text(let text):
            if let image = Markdown.image(text) {
                MarkdownPicture(alt: image.alt, source: image.source, width: MarkdownStyle.measure)
            } else {
                Text(Markdown.inline(text)).fixedSize(horizontal: false, vertical: true).frame(maxWidth: MarkdownStyle.measure, alignment: .leading)
            }
        case .quote(let text):
            Text(Markdown.inline(text)).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                .padding(.leading, MarkdownStyle.quoteIndent)
                .overlay(alignment: .leading) { Capsule().fill(Ink.strongLine).frame(width: MarkdownStyle.quoteBar) }
                .frame(maxWidth: MarkdownStyle.measure, alignment: .leading)
        case .rule:
            Rectangle().fill(Ink.line).frame(height: 1).padding(.vertical, 4)
        case .table(let head, let rows):
            MarkdownTable(head: head, rows: rows).padding(.vertical, 2)
        }
    }
}

private extension Markdown.Block {
    /// Text set in lines of the body's height, which a fold may cut between.
    var isProse: Bool {
        switch self {
        case .text(let text): Markdown.image(text) == nil
        case .item, .quote: true
        case .heading, .code, .rule, .table: false
        }
    }
}
