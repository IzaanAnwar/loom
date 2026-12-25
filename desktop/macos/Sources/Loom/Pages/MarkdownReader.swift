import AppKit
import SwiftUI

/// A markdown document as a reader shows it: one text, selectable from any block to any other and copied as plain
/// markdown, searchable with the Find menu (⌘F) once it opens, its links live, its pictures in place and its tables
/// as text. The text is built off the main thread and goes in a screenful at a time, and TextKit 2 lays out only
/// what is on screen, so a 25,000-character document opens as fast as a short one. It looks as `MarkdownText`
/// does: both take their styles from `MarkdownStyle`.
struct MarkdownReader: NSViewRepresentable {
    let source: String
    /// Where the document's relative pictures and links start from.
    let folder: URL?
    /// Plain text (a log, a source file, HTML as its source), shown as written in the code face.
    var isPlain = false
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
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        context.coordinator.scrolled = scrolled
        context.coordinator.openURL = context.environment.openURL
        context.coordinator.show(source, folder: folder, isPlain: isPlain)
    }

    static func dismantleNSView(_ scroll: NSScrollView, coordinator: Coordinator) { coordinator.stop() }

    @MainActor final class Coordinator: NSObject, NSTextLayoutManagerDelegate, NSTextViewDelegate {
        var scrolled: Binding<Bool> = .constant(false)
        /// The window's link action: every link in a document goes through `LinkPolicy`, never straight to macOS.
        var openURL: OpenURLAction?
        private weak var text: ReaderTextView?
        private weak var scroll: NSScrollView?
        private var document: ReaderSource?
        /// The line width the text is set, or being set, for.
        private var width: CGFloat = 0
        /// The text being built or its tables set again, off the main thread; a newer one cancels it.
        private var work: Task<Void, Never>?
        /// The whole document is in the text, not only its first parts.
        private var isWhole = false
        private var observer: NSObjectProtocol?

        func textView(_ textView: NSTextView, clickedOnLink link: Any, at charIndex: Int) -> Bool {
            let url = (link as? URL) ?? (link as? String).flatMap(URL.init(string:))
            if let url { openURL?(url) }
            return true
        }

        func attach(_ scroll: NSScrollView, _ text: ReaderTextView) {
            self.text = text
            self.scroll = scroll
            text.delegate = self
            text.textLayoutManager?.delegate = self
            text.widthChanged = { [weak self] in self?.widthChanged() }
            scroll.contentView.postsBoundsChangedNotifications = true
            observer = NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: scroll.contentView, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self, let clip = self.scroll?.contentView else { return }
                    let moved = clip.bounds.minY > 0.5
                    if self.scrolled.wrappedValue != moved { self.scrolled.wrappedValue = moved }
                }
            }
        }

        /// The old document goes at once; the new one shows when it is built (at once when it was made ready ahead),
        /// from its top, with the keyboard in it so Find and Select All work on it.
        func show(_ source: String, folder: URL?, isPlain: Bool) {
            let next = ReaderSource(source: source, folder: folder, isPlain: isPlain)
            guard let text, next != document else { return }
            document = next
            work?.cancel()
            text.textStorage?.setAttributedString(NSAttributedString())
            isWhole = false
            width = 0
            widthChanged()
        }

        /// The column has a width, or a new one once a resize ends. A document not wholly shown yet is built again for
        /// it; a shown one sets only its tables again, in place, so the selection and the place in the text stay.
        func widthChanged() {
            guard let text, let document, text.lineWidth > 0, text.lineWidth != width else { return }
            width = text.lineWidth
            ReaderAhead.width = width
            work?.cancel()
            if isWhole {
                work = setTables(width: width)
            } else {
                text.textStorage?.setAttributedString(NSAttributedString())
                work = build(document, width: width)
            }
        }

        func stop() {
            work?.cancel()
            if let observer { NotificationCenter.default.removeObserver(observer) }
        }

        /// The document goes in part by part, a frame apart: the first part fills the screen at once, and no frame lays
        /// out more than one part.
        private func build(_ document: ReaderSource, width: CGFloat) -> Task<Void, Never> {
            let ahead = ReaderAhead.take(document, width: width)
            let ready = ahead?.parts.made
            if let first = ready?.first { put(first, isFirst: true) }
            return Task { [weak self] in
                let parts = if let ready { Array(ready.dropFirst()) } else if let ahead { await ahead.finish() } else { await document.parts(width: width) }
                for (index, part) in parts.enumerated() {
                    if index > 0 || ready != nil { try? await Task.sleep(for: .milliseconds(8)) }
                    guard !Task.isCancelled, let self else { return }
                    put(part, isFirst: index == 0 && ready == nil)
                }
                guard !Task.isCancelled else { return }
                self?.isWhole = true
            }
        }

        private func put(_ part: NSAttributedString, isFirst: Bool) {
            guard let text, let storage = text.textStorage else { return }
            storage.append(part)
            if isFirst {
                text.scroll(.zero)
                text.window?.makeFirstResponder(text)
            }
        }

        private func setTables(width: CGFloat) -> Task<Void, Never>? {
            guard let storage = text?.textStorage else { return nil }
            var tables: [(range: NSRange, table: ReaderTable)] = []
            storage.enumerateAttribute(.markdownTable, in: NSRange(location: 0, length: storage.length)) { value, range, _ in
                if let table = value as? ReaderTable { tables.append((range, table)) }
            }
            guard !tables.isEmpty else { return nil }
            let cells = tables.map(\.table)
            return Task { [weak self] in
                let rows = await ReaderDocument.rows(cells, width: width)
                guard !Task.isCancelled, let text = self?.text, let storage = text.textStorage else { return }
                let selection = text.selectedRanges
                storage.beginEditing()
                for (table, rows) in zip(tables, rows).reversed() { storage.replaceCharacters(in: table.range, with: rows) }
                storage.endEditing()
                text.selectedRanges = selection.filter { NSMaxRange($0.rangeValue) <= storage.length }.nonEmpty ?? [NSValue(range: NSRange(location: 0, length: 0))]
            }
        }

        nonisolated func textLayoutManager(_ textLayoutManager: NSTextLayoutManager, textLayoutFragmentFor location: any NSTextLocation,
                                           in textElement: NSTextElement) -> NSTextLayoutFragment {
            let paragraph = (textElement as? NSTextParagraph)?.attributedString
            let first = paragraph.flatMap { $0.length > 0 ? $0.attributes(at: 0, effectiveRange: nil) : nil } ?? [:]
            return BlockFragment(textElement: textElement, range: textElement.elementRange,
                                 kind: (first[.markdownBlock] as? String).flatMap(BlockFragment.Kind.init),
                                 tableWidth: (first[.markdownTable] as? ReaderTable)?.drawnWidth ?? 0)
        }
    }
}

private extension Array {
    var nonEmpty: Self? { isEmpty ? nil : self }
}

/// The reader's text: its column centred in the view, and its selection copied as plain markdown (a table as its rows,
/// a picture as its alt text).
final class ReaderTextView: NSTextView {
    var widthChanged: () -> Void = {}

    /// The width a line of the document runs to.
    var lineWidth: CGFloat {
        min(MarkdownStyle.measure, max(0, frame.width - 2 * MarkdownStyle.readerMargin)) - 2 * (textContainer?.lineFragmentPadding ?? 0)
    }

    override func setFrameSize(_ size: NSSize) {
        super.setFrameSize(size)
        let side = max(MarkdownStyle.readerMargin, (size.width - MarkdownStyle.measure) / 2)
        if textContainerInset.width != side { textContainerInset = NSSize(width: side, height: MarkdownStyle.readerTop) }
        if !inLiveResize { widthChanged() }
    }

    override func viewDidEndLiveResize() {
        super.viewDidEndLiveResize()
        widthChanged()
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
        return out.replacingOccurrences(of: "\u{2028}", with: "\n").replacingOccurrences(of: "\t", with: " ")
    }
}

nonisolated extension NSAttributedString.Key {
    /// Which drawn block a paragraph is: "code", "quote", "rule", or a table's "tableHead", "tableRow" or "tableEnd".
    static let markdownBlock = NSAttributedString.Key("loom.markdownBlock")
    /// The table a stretch of rows was set from, to set it again for a new width.
    static let markdownTable = NSAttributedString.Key("loom.markdownTable")
    /// The markdown a stretch stands for when copied, where it is drawn as something else.
    static let markdownSource = NSAttributedString.Key("loom.markdownSource")
}

/// A paragraph with something drawn under it: a code block's ground, a quote's bar, a rule's line, a table row's
/// ground and the line above it.
private nonisolated final class BlockFragment: NSTextLayoutFragment {
    enum Kind: String { case code, quote, rule, tableHead, tableRow, tableEnd }
    let kind: Kind?
    let tableWidth: CGFloat

    init(textElement: NSTextElement, range: NSTextRange?, kind: Kind?, tableWidth: CGFloat) {
        self.kind = kind
        self.tableWidth = tableWidth
        super.init(textElement: textElement, range: range)
    }

    required init?(coder: NSCoder) {
        kind = nil
        tableWidth = 0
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
        case .tableHead, .tableRow, .tableEnd:
            CGRect(x: 0, y: lines.minY - MarkdownStyle.Table.cellPadding, width: tableWidth, height: lines.height + 2 * MarkdownStyle.Table.cellPadding)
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
            case .tableHead, .tableRow, .tableEnd:
                // One ground for the table: rows meet edge to edge, the first rounds its top, the last its foot.
                let radius = Radius.row
                let reach = kind == .tableHead ? CGRect(x: shape.minX, y: shape.minY, width: shape.width, height: shape.height + radius)
                    : kind == .tableEnd ? CGRect(x: shape.minX, y: shape.minY - radius, width: shape.width, height: shape.height + radius)
                    : shape
                context.saveGState()
                context.clip(to: shape)
                context.addPath(CGPath(roundedRect: reach, cornerWidth: kind == .tableRow ? 0 : radius, cornerHeight: kind == .tableRow ? 0 : radius, transform: nil))
                context.setFillColor(NSColor(Ink.fill).cgColor)
                context.fillPath()
                context.restoreGState()
                if kind != .tableHead {
                    context.setFillColor(NSColor(Ink.line).cgColor)
                    context.fill(CGRect(x: shape.minX + MarkdownStyle.Table.inset, y: shape.minY, width: shape.width - 2 * MarkdownStyle.Table.inset, height: 1))
                }
            }
            context.restoreGState()
        }
        super.draw(at: point, in: context)
    }
}

/// What a reader shows: its text, where its pictures start from, and whether it is plain text.
private nonisolated struct ReaderSource: Equatable, Sendable {
    let source: String
    let folder: URL?
    let isPlain: Bool

    @concurrent func parts(width: CGFloat) async -> sending [NSAttributedString] {
        isPlain ? await ReaderDocument.plain(source) : await ReaderDocument.build(source, folder: folder, width: width)
    }
}

/// A document made ready before it shows: the page that opens it waits for this (as it waits for the file), at most
/// half a second, and the reader then puts its first screen in the frame it appears, so the old document stays until
/// the new one can draw. A longer build goes on behind; the reader streams the document in part by part as before.
@MainActor enum ReaderAhead {
    /// The line width the last reader set its text for: the width the next one most likely has.
    fileprivate static var width: CGFloat = 0
    /// The one build made ahead, finished or not: a newer one cancels it, and the reader that opens it takes it over.
    private static var building: Build?

    /// A document's parts, built: set on the main actor once the whole build is done, never by a cancelled one.
    final class Parts {
        fileprivate(set) var made: [NSAttributedString]?
    }

    fileprivate struct Build {
        let document: ReaderSource
        let width: CGFloat
        let parts: Parts
        let task: Task<Void, Never>

        /// Its parts once built; when the reader waiting for them goes, the build goes too.
        func finish() async -> [NSAttributedString] {
            await withTaskCancellationHandler { await task.value } onCancel: { [task] in task.cancel() }
            return parts.made ?? []
        }
    }

    static func prepare(_ source: String, folder: URL?, isPlain: Bool = false, limit: Duration = .milliseconds(500)) async {
        let document = ReaderSource(source: source, folder: folder, isPlain: isPlain)
        let width = width
        guard width > 0 else { return }
        if building?.document != document || building?.width != width {
            building?.task.cancel()
            let parts = Parts()
            let task = Task {
                let made = await document.parts(width: width)
                if !Task.isCancelled { parts.made = made }
            }
            building = Build(document: document, width: width, parts: parts, task: task)
        }
        guard let task = building?.task else { return }
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await task.value }
            group.addTask { try? await Task.sleep(for: limit) }
            await group.next()
            group.cancelAll()
        }
    }

    /// The build for this document at this width, finished or not; the reader owns it from here.
    fileprivate static func take(_ document: ReaderSource, width: CGFloat) -> Build? {
        guard let building, building.document == document else { return nil }
        self.building = nil
        // Built for another width, it is of no use to anyone: the reader builds its own.
        guard building.width == width else {
            building.task.cancel()
            return nil
        }
        return building
    }
}

/// A document's blocks as one styled text, built off the main thread.
private nonisolated enum ReaderDocument {
    /// Runs off the main actor; the parts it hands back are the caller's alone.
    @concurrent static func build(_ source: String, folder: URL?, width: CGFloat) async -> sending [NSAttributedString] {
        let out = NSMutableAttributedString()
        for block in Markdown.blocks(source) {
            if Task.isCancelled { break }
            out.append(paragraph(block, folder: folder, width: width))
            out.append(NSAttributedString(string: "\n", attributes: [.font: body]))
        }
        if out.length > 0 { out.deleteCharacters(in: NSRange(location: out.length - 1, length: 1)) }
        return parts(out)
    }

    /// Text shown as written, in the code face; a long log is made into text off the main actor too.
    @concurrent static func plain(_ source: String) async -> sending [NSAttributedString] {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = 3
        return parts(NSAttributedString(string: source, attributes: [.font: mono, .foregroundColor: NSColor(Ink.label), .paragraphStyle: style]))
    }

    /// A text cut into parts of about a screenful, each ending with its last paragraph: laying out one part fits in a
    /// frame, the whole of a long document does not.
    private static func parts(_ text: NSAttributedString) -> [NSAttributedString] {
        let string = text.string as NSString
        var parts: [NSAttributedString] = []
        var start = 0
        while start < string.length {
            let reach = start + partLength
            let breakAt = reach >= string.length ? NSNotFound
                : string.range(of: "\n", range: NSRange(location: reach, length: string.length - reach)).location
            let end = breakAt == NSNotFound ? string.length : breakAt + 1
            parts.append(text.attributedSubstring(from: NSRange(location: start, length: end - start)))
            start = end
        }
        return parts
    }

    private static let partLength = 4000

    fileprivate static var body: NSFont { MarkdownStyle.font(MarkdownStyle.documentSize) }
    private static var mono: NSFont { MarkdownStyle.codeFont() }
    private static let gap: CGFloat = 10

    fileprivate static func style(_ change: (NSMutableParagraphStyle) -> Void = { _ in }) -> NSParagraphStyle {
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
            let out = styled(text, font: MarkdownStyle.font(look.size, weight: look.weight), color: NSColor(Ink.label), folder: folder)
            out.addAttributes([.paragraphStyle: style { $0.paragraphSpacingBefore = look.above; $0.paragraphSpacing = 6 },
                               .kern: level == 1 ? -0.3 : 0], range: NSRange(location: 0, length: out.length))
            return out
        case .text(let text):
            if let image = Markdown.image(text) { return picture(image.alt, Markdown.picture(image.source, in: folder, width: MarkdownStyle.measure)) }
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
            return Self.rows(ReaderTable(head: head, rows: rows, folder: folder), width: width)
        }
    }

    /// A paragraph's inline markdown in the document's type: bold, italics, code and links as runs of their own.
    fileprivate static func styled(_ text: String, font: NSFont, color: NSColor, folder: URL?) -> NSMutableAttributedString {
        let inline = Markdown.inline(text)
        let out = NSMutableAttributedString()
        for run in inline.runs {
            let intent = run.inlinePresentationIntent ?? []
            var face = intent.contains(.code) ? MarkdownStyle.inlineCode(in: font) : font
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
            let config = NSImage.SymbolConfiguration(pointSize: MarkdownStyle.checkboxSize, weight: .regular)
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
        attachment.image?.accessibilityDescription = alt
        let out = NSMutableAttributedString(attributedString: NSAttributedString(attachment: attachment))
        out.addAttributes([.markdownSource: "![\(alt)]", .paragraphStyle: style()], range: NSRange(location: 0, length: out.length))
        return out
    }
}

/// A table's cells, kept with its rows so they can be set again for a new line width, and the width its ground is
/// drawn at.
nonisolated final class ReaderTable: NSObject, Sendable {
    let head: [String]
    let rows: [[String]]
    let folder: URL?
    let drawnWidth: CGFloat

    init(head: [String], rows: [[String]], folder: URL?, drawnWidth: CGFloat = 0) {
        self.head = head
        self.rows = rows
        self.folder = folder
        self.drawnWidth = drawnWidth
    }
}

nonisolated extension ReaderDocument {
    /// Tables set again for a new line width, off the main actor.
    @concurrent static func rows(_ tables: [ReaderTable], width: CGFloat) async -> sending [NSAttributedString] {
        tables.map { rows($0, width: width) }
    }

    /// A table as text: one paragraph a row, its columns set at tab stops, each cell broken into lines that fit its
    /// column, so VoiceOver reads the cells and Find finds them. A cell's picture sits in it at most 240 points wide.
    /// It looks as `MarkdownTable` does in a page: the same type, lines and ground. Copied, a row is its markdown row.
    static func rows(_ table: ReaderTable, width: CGFloat) -> NSAttributedString {
        typealias T = MarkdownStyle.Table
        let headFont = MarkdownStyle.font(T.headSize, weight: .medium)
        let cells: [[NSAttributedString]] = [table.head.map { styled($0, font: headFont, color: NSColor(Ink.tertiary), folder: table.folder) }]
            + table.rows.map { row in row.map { cell($0, folder: table.folder) } }
        let columns = table.head.count
        let room = max(0, width - 2 * T.inset - CGFloat(columns - 1) * T.columnGap)
        let natural = (0..<columns).map { column in cells.map { ceil($0[column].size().width) }.max() ?? 0 }
        let widths = fit(natural, into: room)
        let table = ReaderTable(head: table.head, rows: table.rows, folder: table.folder,
                                drawnWidth: min(width, widths.reduce(0, +) + CGFloat(columns - 1) * T.columnGap + 2 * T.inset))
        var stops: [NSTextTab] = []
        var x = T.inset
        for column in 0..<columns {
            if column > 0 { stops.append(NSTextTab(textAlignment: .left, location: x)) }
            x += widths[column] + T.columnGap
        }
        let out = NSMutableAttributedString()
        let sources = ([table.head] + table.rows).map { "| " + $0.joined(separator: " | ") + " |" }
        for (index, row) in cells.enumerated() {
            let wrapped = (0..<columns).map { Self.lines(of: row[$0], width: widths[$0]) }
            let paragraph = NSMutableAttributedString()
            for line in 0..<(wrapped.map(\.count).max() ?? 1) {
                if line > 0 { paragraph.append(NSAttributedString(string: "\u{2028}", attributes: [.font: body])) }
                for column in 0..<columns {
                    if column > 0 { paragraph.append(NSAttributedString(string: "\t", attributes: [.font: body])) }
                    if line < wrapped[column].count { paragraph.append(wrapped[column][line]) }
                }
            }
            let kind = index == 0 ? "tableHead" : index == cells.count - 1 ? "tableEnd" : "tableRow"
            let source = index == 0 ? sources[0] + "\n" + "| " + table.head.map { _ in "---" }.joined(separator: " | ") + " |" : sources[index]
            paragraph.addAttributes([.paragraphStyle: style {
                $0.firstLineHeadIndent = T.inset
                $0.headIndent = T.inset
                $0.tabStops = stops
                $0.lineSpacing = 2
                $0.paragraphSpacingBefore = T.cellPadding
                $0.paragraphSpacing = T.cellPadding + (kind == "tableEnd" ? 10 : 0)
            }, .markdownBlock: kind, .markdownTable: table, .markdownSource: source], range: NSRange(location: 0, length: paragraph.length))
            if index > 0 { out.append(NSAttributedString(string: "\n", attributes: [.font: body, .markdownTable: table])) }
            out.append(paragraph)
        }
        return out
    }

    private static func cell(_ text: String, folder: URL?) -> NSAttributedString {
        guard let image = Markdown.image(text) else { return styled(text, font: body, color: NSColor(Ink.label), folder: folder) }
        guard let picture = Markdown.picture(image.source, in: folder, width: pictureWidth) else {
            return NSAttributedString(string: image.alt.isEmpty ? "An image that can’t be shown" : image.alt,
                                      attributes: [.font: MarkdownStyle.font(MarkdownStyle.noteSize), .foregroundColor: NSColor(Ink.tertiary)])
        }
        let attachment = NSTextAttachment()
        attachment.image = picture
        picture.accessibilityDescription = image.alt
        let scale = min(1, pictureWidth / max(picture.size.width, 1))
        attachment.bounds = CGRect(x: 0, y: 0, width: picture.size.width * scale, height: picture.size.height * scale)
        return NSAttributedString(attachment: attachment)
    }

    private static let pictureWidth: CGFloat = 240

    /// A cell's text broken into the lines its column holds.
    private static func lines(of text: NSAttributedString, width: CGFloat) -> [NSAttributedString] {
        guard text.length > 0 else { return [] }
        let typesetter = CTTypesetterCreateWithAttributedString(text as CFAttributedString)
        var out: [NSAttributedString] = []
        var start = 0
        while start < text.length {
            let count = max(1, CTTypesetterSuggestLineBreak(typesetter, start, Double(max(width, 1))))
            let line = NSMutableAttributedString(attributedString: text.attributedSubstring(from: NSRange(location: start, length: count)))
            while line.length > 0, let last = line.string.unicodeScalars.last, CharacterSet.whitespacesAndNewlines.contains(last) {
                line.deleteCharacters(in: NSRange(location: line.length - 1, length: 1))
            }
            out.append(line)
            start += count
        }
        return out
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
