import AppKit
import SwiftUI

/// A markdown document as a reader shows it: one text, selectable from any block to any other and copied as plain
/// markdown, searchable with ⌘F, its links live and its pictures and tables in place. TextKit 2 lays out only what is
/// on screen and the text is built off the main thread, so a 25,000-character document opens as fast as a short one.
/// It looks as `MarkdownText` does: both take their styles from `MarkdownStyle`.
struct MarkdownReader: View {
    let source: String
    /// Where the document's relative pictures and links start from.
    let folder: URL?
    @State private var finder = ReaderFinder()

    var body: some View {
        ReaderHost(source: source, folder: folder, finder: finder)
            .background {
                // Find answers wherever focus is in the window, as in any reader.
                Group {
                    Button("Find") { finder.run(.showFindInterface) }.keyboardShortcut("f")
                    Button("Find Next") { finder.run(.nextMatch) }.keyboardShortcut("g")
                    Button("Find Previous") { finder.run(.previousMatch) }.keyboardShortcut("g", modifiers: [.command, .shift])
                    Button("Use Selection for Find") { finder.run(.setSearchString) }.keyboardShortcut("e")
                }
                .opacity(0)
                .accessibilityHidden(true)
            }
    }
}

/// Runs the find bar's actions on the reader's text.
@MainActor final class ReaderFinder {
    weak var text: NSTextView?

    func run(_ action: NSTextFinder.Action) {
        let item = NSMenuItem()
        item.tag = action.rawValue
        text?.performTextFinderAction(item)
    }
}

private struct ReaderHost: NSViewRepresentable {
    let source: String
    let folder: URL?
    let finder: ReaderFinder
    @Environment(\.pageScrolled) private var scrolled

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> NSScrollView {
        let text = ReaderTextView(usingTextLayoutManager: true)
        text.isEditable = false
        text.isSelectable = true
        text.drawsBackground = false
        text.importsGraphics = false
        text.usesFindBar = true
        text.isIncrementalSearchingEnabled = true
        text.isVerticallyResizable = true
        text.isHorizontallyResizable = false
        text.autoresizingMask = [.width]
        text.textContainer?.widthTracksTextView = true
        text.linkTextAttributes = [.foregroundColor: NSColor(Ink.accent), .cursor: NSCursor.pointingHand]
        text.setAccessibilityLabel("Document")

        let scroll = NSScrollView()
        scroll.drawsBackground = false
        scroll.hasVerticalScroller = true
        scroll.autohidesScrollers = true
        scroll.findBarPosition = .aboveContent
        scroll.documentView = text
        context.coordinator.attach(scroll, text)
        finder.text = text
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.scrolled = scrolled
        context.coordinator.openURL = context.environment.openURL
        context.coordinator.show(source, folder: folder)
    }

    static func dismantleNSView(_ scroll: NSScrollView, coordinator: Coordinator) { coordinator.stop() }

    @MainActor final class Coordinator: NSObject, NSTextLayoutManagerDelegate, NSTextViewDelegate {
        var scrolled: Binding<Bool> = .constant(false)
        /// The window's link action: every link in a document goes through `LinkPolicy`, never straight to macOS.
        var openURL: OpenURLAction?
        private weak var text: ReaderTextView?
        /// What is shown: the text, and the line width its tables were drawn for.
        private var shown: (source: String, width: CGFloat)?
        private var folder: URL?
        private var building: Task<Void, Never>?
        private var observer: NSObjectProtocol?

        func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
            let url = (link as? URL) ?? (link as? String).flatMap(URL.init(string:))
            if let url { openURL?(url) }
            return true
        }

        func attach(_ scroll: NSScrollView, _ text: ReaderTextView) {
            self.text = text
            text.delegate = self
            text.textLayoutManager?.delegate = self
            text.widthChanged = { [weak self] in self?.widthChanged() }
            scroll.contentView.postsBoundsChangedNotifications = true
            observer = NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: scroll.contentView, queue: .main) { [weak self] note in
                MainActor.assumeIsolated {
                    guard let self, let clip = note.object as? NSClipView else { return }
                    let moved = clip.bounds.minY > 0.5
                    if self.scrolled.wrappedValue != moved { self.scrolled.wrappedValue = moved }
                }
            }
        }

        /// The old document goes at once; the new one shows when it is built, from its top. A new line width only
        /// redraws the tables to fit it, keeping the place in the text.
        func show(_ source: String, folder: URL?) {
            guard let text else { return }
            let width = text.lineWidth
            guard shown?.source != source || shown?.width != width else { return }
            let isNew = shown?.source != source
            shown = (source, width)
            self.folder = folder
            building?.cancel()
            if isNew { text.textStorage?.setAttributedString(NSAttributedString()) }
            building = Task { [weak self] in
                let built = await ReaderDocument.build(source, folder: folder, width: width)
                guard !Task.isCancelled, let text = self?.text else { return }
                let place = text.enclosingScrollView?.contentView.bounds.origin ?? .zero
                text.textStorage?.setAttributedString(built.text)
                text.scroll(isNew ? .zero : place)
            }
        }

        /// The column changed width: tables are drawn again for it.
        func widthChanged() {
            guard let shown else { return }
            show(shown.source, folder: folder)
        }

        func stop() {
            building?.cancel()
            if let observer { NotificationCenter.default.removeObserver(observer) }
        }

        nonisolated func textLayoutManager(_ textLayoutManager: NSTextLayoutManager, textLayoutFragmentFor location: any NSTextLocation,
                                           in textElement: NSTextElement) -> NSTextLayoutFragment {
            let paragraph = (textElement as? NSTextParagraph)?.attributedString
            let kind = paragraph.flatMap { $0.length > 0 ? $0.attribute(.markdownBlock, at: 0, effectiveRange: nil) as? String : nil }
            return BlockFragment(textElement: textElement, range: textElement.elementRange, kind: kind.flatMap(BlockFragment.Kind.init))
        }
    }
}

/// The reader's text: its column centred in the view, and its selection copied as plain markdown (a table as its rows,
/// a picture as its alt text).
final class ReaderTextView: NSTextView {
    var widthChanged: () -> Void = {}

    /// The width a line of the document runs to.
    var lineWidth: CGFloat { min(MarkdownStyle.measure, max(0, frame.width - 64)) - 2 * (textContainer?.lineFragmentPadding ?? 0) }

    override func setFrameSize(_ size: NSSize) {
        let before = lineWidth
        super.setFrameSize(size)
        let side = max(32, (size.width - MarkdownStyle.measure) / 2)
        if textContainerInset.width != side { textContainerInset = NSSize(width: side, height: 26) }
        if lineWidth != before { widthChanged() }
    }

    override func writeSelection(to pboard: NSPasteboard, types: [NSPasteboard.PasteboardType]) -> Bool {
        guard let storage = textStorage else { return false }
        let parts = selectedRanges.map(\.rangeValue).filter { $0.length > 0 }.map { Self.markdown(storage.attributedSubstring(from: $0)) }
        guard !parts.isEmpty else { return false }
        pboard.clearContents()
        return pboard.setString(parts.joined(separator: "\n"), forType: .string)
    }

    /// A stretch of the document as the markdown it shows: what was drawn in place of the source (a list's marker, a
    /// table, a picture) goes back to its source.
    static func markdown(_ text: NSAttributedString) -> String {
        var out = ""
        text.enumerateAttribute(.markdownSource, in: NSRange(location: 0, length: text.length)) { value, range, _ in
            out += (value as? String) ?? text.attributedSubstring(from: range).string
        }
        return out.replacingOccurrences(of: "\u{2028}", with: "\n")
    }
}

extension NSAttributedString.Key {
    /// Which drawn block a paragraph is: "code", "quote" or "rule".
    static let markdownBlock = NSAttributedString.Key("loom.markdownBlock")
    /// The markdown a stretch stands for when copied, where it is drawn as something else.
    static let markdownSource = NSAttributedString.Key("loom.markdownSource")
}

/// A paragraph with something drawn under it: a code block's ground, a quote's bar, a rule's line.
private final class BlockFragment: NSTextLayoutFragment {
    enum Kind: String { case code, quote, rule }
    let kind: Kind?

    init(textElement: NSTextElement, range: NSTextRange?, kind: Kind?) {
        self.kind = kind
        super.init(textElement: textElement, range: range)
    }

    required init?(coder: NSCoder) {
        kind = nil
        super.init(coder: coder)
    }

    /// The lines' extent, in the fragment's own space.
    private var lines: CGRect { textLineFragments.map(\.typographicBounds).reduce(CGRect.null) { $0.union($1) } }

    private var ground: CGRect {
        switch kind {
        case .code: CGRect(x: 0, y: lines.minY - MarkdownStyle.codeInset, width: layoutFragmentFrame.width,
                           height: lines.height + 2 * MarkdownStyle.codeInset)
        case .quote: CGRect(x: 0, y: lines.minY, width: MarkdownStyle.quoteBar, height: lines.height)
        case .rule: CGRect(x: 0, y: lines.midY.rounded(), width: layoutFragmentFrame.width, height: 1)
        case nil: .null
        }
    }

    override var renderingSurfaceBounds: CGRect {
        kind == nil ? super.renderingSurfaceBounds : super.renderingSurfaceBounds.union(ground.insetBy(dx: -1, dy: -1))
    }

    override func draw(at point: CGPoint, in context: CGContext) {
        if let kind {
            let shape = ground.offsetBy(dx: point.x, dy: point.y)
            context.saveGState()
            switch kind {
            case .code:
                let path = CGPath(roundedRect: shape, cornerWidth: Radius.chip + 1, cornerHeight: Radius.chip + 1, transform: nil)
                context.addPath(path)
                context.setFillColor(NSColor(Ink.fill).cgColor)
                context.fillPath()
                context.addPath(CGPath(roundedRect: shape.insetBy(dx: 0.5, dy: 0.5), cornerWidth: Radius.chip + 1, cornerHeight: Radius.chip + 1, transform: nil))
                context.setStrokeColor(NSColor(Ink.line).cgColor)
                context.setLineWidth(1)
                context.strokePath()
            case .quote:
                context.addPath(CGPath(roundedRect: shape, cornerWidth: shape.width / 2, cornerHeight: shape.width / 2, transform: nil))
                context.setFillColor(NSColor(Ink.strongLine).cgColor)
                context.fillPath()
            case .rule:
                context.setFillColor(NSColor(Ink.line).cgColor)
                context.fill(shape)
            }
            context.restoreGState()
        }
        super.draw(at: point, in: context)
    }
}

/// A document's blocks as one styled text, built off the main thread.
private enum ReaderDocument {
    struct Built: @unchecked Sendable { let text: NSAttributedString }

    static func build(_ source: String, folder: URL?, width: CGFloat) async -> Built {
        let out = NSMutableAttributedString()
        for block in Markdown.blocks(source) {
            if Task.isCancelled { break }
            out.append(paragraph(block, folder: folder, width: width))
            out.append(NSAttributedString(string: "\n", attributes: [.font: body]))
        }
        if out.length > 0 { out.deleteCharacters(in: NSRange(location: out.length - 1, length: 1)) }
        return Built(text: out)
    }

    private static let body = NSFont.systemFont(ofSize: MarkdownStyle.documentSize)
    private static let mono = NSFont.monospacedSystemFont(ofSize: MarkdownStyle.codeSize, weight: .regular)
    private static let gap: CGFloat = 10

    private static func style(_ change: (NSMutableParagraphStyle) -> Void = { _ in }) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = MarkdownStyle.documentLineSpacing
        style.paragraphSpacing = gap
        change(style)
        return style
    }

    private static func paragraph(_ block: Markdown.Block, folder: URL?, width: CGFloat) -> NSAttributedString {
        switch block {
        case .heading(let level, let text):
            let look = MarkdownStyle.heading(level, inDocument: true)
            let out = styled(text, font: .systemFont(ofSize: look.size, weight: look.weight), color: NSColor(Ink.label), folder: folder)
            out.addAttributes([.paragraphStyle: style { $0.paragraphSpacingBefore = look.above; $0.paragraphSpacing = 6 },
                               .kern: level == 1 ? -0.3 : 0], range: NSRange(location: 0, length: out.length))
            return out
        case .text(let text):
            if let image = Markdown.image(text) { return picture(image.alt, Markdown.picture(image.source, in: folder)) }
            let out = styled(text, font: body, color: NSColor(Ink.label), folder: folder)
            out.addAttribute(.paragraphStyle, value: style(), range: NSRange(location: 0, length: out.length))
            return out
        case .quote(let text):
            let out = styled(text, font: body, color: NSColor(Ink.secondary), folder: folder)
            out.addAttributes([.paragraphStyle: style { $0.firstLineHeadIndent = MarkdownStyle.quoteIndent; $0.headIndent = MarkdownStyle.quoteIndent },
                               .markdownBlock: "quote"], range: NSRange(location: 0, length: out.length))
            return out
        case .item(let text, let marker, let level):
            let lead = CGFloat(level) * MarkdownStyle.listIndent
            let hang = lead + 18
            let out = NSMutableAttributedString(attributedString: self.marker(marker, level: level))
            out.append(NSAttributedString(string: "\t", attributes: [.font: body, .markdownSource: " "]))
            out.append(styled(text, font: body, color: NSColor(Ink.label), folder: folder))
            out.addAttribute(.paragraphStyle, value: style {
                $0.firstLineHeadIndent = lead
                $0.headIndent = hang
                $0.tabStops = [NSTextTab(textAlignment: .left, location: hang)]
                $0.paragraphSpacing = 4
            }, range: NSRange(location: 0, length: out.length))
            return out
        case .code(let text):
            let out = NSMutableAttributedString(string: text.replacingOccurrences(of: "\n", with: "\u{2028}"),
                                                attributes: [.font: mono, .foregroundColor: NSColor(Ink.label), .markdownBlock: "code"])
            out.addAttribute(.paragraphStyle, value: style {
                $0.lineSpacing = 3
                $0.firstLineHeadIndent = MarkdownStyle.codeInset
                $0.headIndent = MarkdownStyle.codeInset
                $0.tailIndent = -MarkdownStyle.codeInset
                $0.paragraphSpacingBefore = MarkdownStyle.codeInset + 2
                $0.paragraphSpacing = MarkdownStyle.codeInset + gap
            }, range: NSRange(location: 0, length: out.length))
            out.addAttribute(.markdownSource, value: "```\n" + text + "\n```", range: NSRange(location: 0, length: out.length))
            return out
        case .rule:
            return NSAttributedString(string: "\u{00A0}", attributes: [.font: body, .markdownBlock: "rule", .markdownSource: "---",
                                                                    .paragraphStyle: style { $0.paragraphSpacingBefore = 4 }])
        case .table(let head, let rows):
            let attachment = NSTextAttachment()
            attachment.image = table(head: head, rows: rows, folder: folder, width: width)
            attachment.bounds = CGRect(origin: .zero, size: attachment.image?.size ?? .zero)
            let source = ([head] + [head.map { _ in "---" }] + rows).map { "| " + $0.joined(separator: " | ") + " |" }.joined(separator: "\n")
            let out = NSMutableAttributedString(attributedString: NSAttributedString(attachment: attachment))
            out.addAttributes([.markdownSource: source, .paragraphStyle: style()], range: NSRange(location: 0, length: out.length))
            return out
        }
    }

    /// A paragraph's inline markdown in the document's type: bold, italics, code and links as runs of their own.
    private static func styled(_ text: String, font: NSFont, color: NSColor, folder: URL?) -> NSMutableAttributedString {
        let inline = Markdown.inline(text)
        let out = NSMutableAttributedString()
        for run in inline.runs {
            let intent = run.inlinePresentationIntent ?? []
            var face = intent.contains(.code) ? NSFont.monospacedSystemFont(ofSize: font.pointSize - 1, weight: .regular) : font
            var traits = face.fontDescriptor.symbolicTraits
            if intent.contains(.stronglyEmphasized) { traits.insert(.bold) }
            if intent.contains(.emphasized) { traits.insert(.italic) }
            if traits != face.fontDescriptor.symbolicTraits { face = NSFont(descriptor: face.fontDescriptor.withSymbolicTraits(traits), size: face.pointSize) ?? face }
            var attributes: [NSAttributedString.Key: Any] = [.font: face, .foregroundColor: color]
            if intent.contains(.code) { attributes[.backgroundColor] = NSColor(Ink.fill) }
            if intent.contains(.strikethrough) { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
            if let link = run.link { attributes[.link] = link.scheme == nil ? folder.map { URL(fileURLWithPath: link.path, relativeTo: $0) } ?? link : link }
            out.append(NSAttributedString(string: String(inline[run.range].characters), attributes: attributes))
        }
        return out
    }

    /// A list item's marker; copied, it is the markdown marker indented to the item's level.
    private static func marker(_ marker: Markdown.Marker, level: Int) -> NSAttributedString {
        let indent = String(repeating: "  ", count: level)
        let tint: [NSAttributedString.Key: Any] = [.font: body, .foregroundColor: NSColor(Ink.tertiary)]
        switch marker {
        case .bullet:
            return NSAttributedString(string: "•", attributes: tint.merging([.markdownSource: indent + "-"]) { $1 })
        case .number(let number):
            return NSAttributedString(string: number + ".", attributes: tint.merging([.markdownSource: indent + number + "."]) { $1 })
        case .box(let checked):
            let attachment = NSTextAttachment()
            let config = NSImage.SymbolConfiguration(pointSize: MarkdownStyle.documentSize - 1, weight: .regular)
                .applying(.init(paletteColors: [NSColor(checked ? Ink.ok : Ink.tertiary)]))
            attachment.image = NSImage(systemSymbolName: checked ? "checkmark.square.fill" : "square", accessibilityDescription: checked ? "Done" : "Not done")?
                .withSymbolConfiguration(config)
            let out = NSMutableAttributedString(attributedString: NSAttributedString(attachment: attachment))
            out.addAttribute(.markdownSource, value: indent + (checked ? "- [x]" : "- [ ]"), range: NSRange(location: 0, length: out.length))
            return out
        }
    }

    /// A picture at most a line wide, or its alt text when it can't be read.
    private static func picture(_ alt: String, _ image: NSImage?) -> NSAttributedString {
        guard let image else {
            return NSAttributedString(string: alt.isEmpty ? "An image that can’t be shown" : alt,
                                      attributes: [.font: body, .foregroundColor: NSColor(Ink.tertiary), .paragraphStyle: style()])
        }
        let attachment = NSTextAttachment()
        attachment.image = image
        let scale = min(1, MarkdownStyle.measure / max(image.size.width, 1))
        attachment.bounds = CGRect(x: 0, y: 0, width: image.size.width * scale, height: image.size.height * scale)
        let out = NSMutableAttributedString(attributedString: NSAttributedString(attachment: attachment))
        out.addAttributes([.markdownSource: "![\(alt)]", .paragraphStyle: style()], range: NSRange(location: 0, length: out.length))
        return out
    }
}

extension ReaderDocument {
    /// A table as one picture: its cells measured here, off the main thread, and drawn only when it is on screen, in
    /// the appearance of the moment. It looks as `MarkdownTable` does in a page: the same type, lines and ground.
    fileprivate static func table(head: [String], rows: [[String]], folder: URL?, width: CGFloat) -> NSImage {
        typealias T = MarkdownStyle.Table
        let headFont = NSFont.systemFont(ofSize: T.headSize, weight: .medium)
        let cells: [[TableCell]] = [head.map { .text(styled($0, font: headFont, color: NSColor(Ink.tertiary), folder: folder)) }]
            + rows.map { row in row.map { text in
                if let image = Markdown.image(text) { return .picture(thumbnail(image.source, in: folder), alt: image.alt) }
                return .text(styled(text, font: body, color: NSColor(Ink.label), folder: folder))
            } }
        let columns = head.count
        let room = max(0, width - 2 * T.inset - CGFloat(columns - 1) * T.columnGap)
        let natural = (0..<columns).map { column in cells.map { $0[column].width(within: .greatestFiniteMagnitude) }.max() ?? 0 }
        let widths = fit(natural, into: room)
        let heights = cells.map { row in (0..<columns).map { row[$0].height(within: widths[$0]) }.max()! + 2 * T.cellPadding }
        let size = CGSize(width: min(width, widths.reduce(0, +) + CGFloat(columns - 1) * T.columnGap + 2 * T.inset),
                          height: heights.reduce(0, +) + CGFloat(rows.count))
        let image = NSImage(size: size, flipped: true) { bounds in
            NSColor(Ink.fill).setFill()
            NSBezierPath(roundedRect: bounds, xRadius: Radius.row, yRadius: Radius.row).fill()
            var y: CGFloat = 0
            for (index, row) in cells.enumerated() {
                if index > 0 {
                    NSColor(Ink.line).setFill()
                    NSRect(x: T.inset, y: y, width: bounds.width - 2 * T.inset, height: 1).fill()
                    y += 1
                }
                var x = T.inset
                for column in 0..<columns {
                    row[column].draw(in: CGRect(x: x, y: y + T.cellPadding, width: widths[column], height: heights[index] - 2 * T.cellPadding))
                    x += widths[column] + T.columnGap
                }
                y += heights[index]
            }
            return true
        }
        image.cacheMode = .never
        image.accessibilityDescription = "Table: " + head.joined(separator: ", ")
        return image
    }

    /// A picture in a table cell, decoded here at the size it is drawn, so drawing it on screen costs no decoding.
    private static func thumbnail(_ source: String, in folder: URL?) -> NSImage? {
        guard let url = source.hasPrefix("/") ? URL(fileURLWithPath: source) : folder?.appendingPathComponent(source),
              let file = CGImageSourceCreateWithURL(url as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(file, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                                                       kCGImageSourceThumbnailMaxPixelSize: TableCell.pictureWidth * 2,
                                                                       kCGImageSourceCreateThumbnailWithTransform: true] as CFDictionary)
        else { return nil }
        return NSImage(cgImage: image, size: CGSize(width: CGFloat(image.width) / 2, height: CGFloat(image.height) / 2))
    }

    /// Column widths that fit `room`: columns narrower than an even share keep their width, the rest share what is left
    /// by how wide they would like to be.
    private static func fit(_ natural: [CGFloat], into room: CGFloat) -> [CGFloat] {
        guard natural.reduce(0, +) > room else { return natural }
        var fixed = Set<Int>()
        while true {
            let left = room - fixed.reduce(0) { $0 + natural[$1] }
            let open = natural.indices.filter { !fixed.contains($0) }
            let share = left / CGFloat(max(open.count, 1))
            let narrow = open.filter { natural[$0] <= share }
            if narrow.isEmpty {
                let wanted = open.reduce(0) { $0 + natural[$1] }
                return natural.indices.map { fixed.contains($0) ? natural[$0] : max(40, left * natural[$0] / max(wanted, 1)) }
            }
            fixed.formUnion(narrow)
        }
    }
}

/// One table cell in the reader: styled text, or a picture at most 240 points wide.
private enum TableCell: @unchecked Sendable {
    case text(NSAttributedString)
    case picture(NSImage?, alt: String)

    static let pictureWidth: CGFloat = 240
    private var alt: NSAttributedString {
        guard case .picture(_, let alt) = self else { return NSAttributedString() }
        return NSAttributedString(string: alt.isEmpty ? "An image that can’t be shown" : alt,
                                  attributes: [.font: NSFont.systemFont(ofSize: 12), .foregroundColor: NSColor(Ink.tertiary)])
    }

    func width(within room: CGFloat) -> CGFloat {
        switch self {
        case .text(let text): ceil(text.boundingRect(with: CGSize(width: room, height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin]).width)
        case .picture(let image?, _): min(Self.pictureWidth, image.size.width)
        case .picture(nil, _): ceil(alt.size().width)
        }
    }

    func height(within width: CGFloat) -> CGFloat {
        switch self {
        case .text(let text): ceil(text.boundingRect(with: CGSize(width: width, height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin]).height)
        case .picture(let image?, _): image.size.height * min(1, min(width, Self.pictureWidth) / max(image.size.width, 1))
        case .picture(nil, _): ceil(alt.size().height)
        }
    }

    func draw(in rect: CGRect) {
        switch self {
        case .text(let text): text.draw(with: rect, options: [.usesLineFragmentOrigin])
        case .picture(let image?, _):
            let scale = min(1, min(rect.width, Self.pictureWidth) / max(image.size.width, 1))
            let frame = CGRect(x: rect.minX, y: rect.minY, width: image.size.width * scale, height: image.size.height * scale)
            NSGraphicsContext.saveGraphicsState()
            NSBezierPath(roundedRect: frame, xRadius: Radius.chip + 1, yRadius: Radius.chip + 1).addClip()
            image.draw(in: frame, from: .zero, operation: .sourceOver, fraction: 1, respectFlipped: true, hints: nil)
            NSGraphicsContext.restoreGraphicsState()
        case .picture(nil, _): alt.draw(in: rect)
        }
    }
}
