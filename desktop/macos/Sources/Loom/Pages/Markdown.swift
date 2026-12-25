import AppKit
import SwiftUI

/// Markdown as loom reads it: the blocks a text is made of (headings, paragraphs, list items, quotes, code, rules and
/// tables), each paragraph's inline styles, and the images it names. Parsed once per text and cached, off the main
/// thread for a long one. `MarkdownText` lays these out in a page; `MarkdownReader` lays out a whole document.
nonisolated enum Markdown {
    enum Marker: Sendable, Hashable { case bullet, number(String), box(Bool) }

    enum Block: Sendable, Hashable {
        case heading(Int, String), code(String), text(String), quote(String), rule
        case item(String, Marker, level: Int)
        case table(head: [String], rows: [[String]])
    }

    /// A text's blocks, parsed once: a conversation redraws its messages often, and parsing is the slow part.
    static func blocks(_ source: String) -> [Block] {
        if let hit = blockCache.object(forKey: source) { return hit.value }
        let blocks = parse(source)
        blockCache.setObject(Box(blocks), forKey: source)
        return blocks
    }

    /// Whether a text's blocks are parsed already.
    static func isParsed(_ source: String) -> Bool { blockCache.object(forKey: source) != nil }

    /// Where the lead of `source` ends once it passes `budget` bytes: at the first cut at or past it. Nil when the text
    /// is within the budget or no cut is left, and the lead is the whole text.
    static func leadEnd(of source: String, past budget: Int) -> String.Index? {
        guard source.utf8.count > budget else { return nil }
        return Cuts(source).first { $0.bytes >= budget }?.end
    }

    /// The last cut at or within `budget` bytes, or nil when the text has none that early. It reads no further.
    static func leadEnd(of source: String, within budget: Int) -> String.Index? {
        Cuts(source, upTo: budget).prefix { $0.bytes <= budget }.last?.end
    }

    /// The places a text may be cut so its start parses to the same first blocks as the whole: before each line that
    /// starts a block after a blank line, never inside a code block, never inside or before a run of blank lines.
    /// Read lazily, line by line, so finding an early cut costs what the text's first lines cost.
    nonisolated struct Cuts: Sequence, IteratorProtocol {
        struct Cut { let end: String.Index; let bytes: Int }

        private let source: String
        /// How many bytes it reads at most.
        private let limit: Int
        private var position: String.Index
        private var bytes = 0
        private var inCode = false
        private var afterBlank = false

        init(_ source: String, upTo limit: Int = .max) {
            self.source = source
            self.limit = limit
            position = source.utf8.startIndex
        }

        mutating func next() -> Cut? {
            let utf8 = source.utf8
            while position < utf8.endIndex, bytes <= limit {
                let start = position
                // No cut falls past the limit, so a line running past it is read only that far: one long line of
                // minified JSON costs what the budget costs.
                let window = limit == .max ? utf8.endIndex
                    : utf8.index(start, offsetBy: limit - bytes + 1, limitedBy: utf8.endIndex) ?? utf8.endIndex
                let newline = utf8[start..<window].firstIndex(of: UInt8(ascii: "\n"))
                position = newline.map { utf8.index(after: $0) } ?? window
                // Bytes, not characters: "\r\n" is one character, and the line ends between its two bytes.
                var line = utf8[start..<(newline ?? window)]
                if newline != nil, line.last == UInt8(ascii: "\r") { line = line.dropLast() }
                let cut = Cut(end: start, bytes: bytes)
                let blank = newline == nil ? Markdown.isBlankToItsEnd(utf8[start...]) : Markdown.isBlank(line)
                let isCut = !inCode && afterBlank && !blank
                bytes += utf8.distance(from: start, to: position)
                if Markdown.isFence(line) { inCode.toggle() }
                afterBlank = blank
                if isCut { return cut }
            }
            return nil
        }
    }

    /// A text's lines, whichever line ends it was written with.
    private static func lines(_ source: String) -> [String] {
        source.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
    }

    /// A line, as its UTF-8 bytes, that opens or closes a code block.
    private static func isFence(_ line: some Sequence<UInt8>) -> Bool { line.drop(while: isSpace).starts(with: "```".utf8) }

    /// A line that ends a paragraph, a quote or a list item.
    private static func isBlank(_ line: some Sequence<UInt8>) -> Bool { line.allSatisfy(isSpace) }

    /// Whether the line that `rest` starts holds only spaces, however far past the window it runs: reads on only
    /// through those spaces, to the end of the text, "\n" or "\r\n".
    private static func isBlankToItsEnd(_ rest: Substring.UTF8View) -> Bool {
        let tail = rest.drop(while: isSpace)
        guard let first = tail.first else { return true }
        return first == UInt8(ascii: "\n") || first == UInt8(ascii: "\r") && tail.dropFirst().first == UInt8(ascii: "\n")
    }

    /// A space or a tab: what may indent a fence or fill a blank line in Markdown, read as bytes so a long text is
    /// scanned without Foundation's trimming.
    private static func isSpace(_ byte: UInt8) -> Bool { byte == UInt8(ascii: " ") || byte == UInt8(ascii: "\t") }

    /// A block's inline markdown (bold, italics, code, links) as styled text, parsed once.
    static func inline(_ text: String) -> AttributedString {
        if let hit = inlineCache.object(forKey: text) { return hit.value }
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        let parsed = (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
        inlineCache.setObject(Box(parsed), forKey: text)
        return parsed
    }

    /// "![alt](path)" alone: its alt text and where the image is.
    static func image(_ text: String) -> (alt: String, source: String)? {
        let bare = text.trimmingCharacters(in: .whitespaces)
        guard bare.hasPrefix("!["), bare.hasSuffix(")"), let middle = bare.range(of: "](") else { return nil }
        return (String(bare[bare.index(bare.startIndex, offsetBy: 2)..<middle.lowerBound]), String(bare[middle.upperBound..<bare.index(before: bare.endIndex)]))
    }

    /// An image a text names, at most `width` points wide: an absolute path, or one relative to the document's folder.
    /// Only a regular file under 40 MB is read (never a pipe or a device a message names), decoded at the size it is
    /// drawn, and kept until the file changes.
    static func picture(_ source: String, in folder: URL?, width: CGFloat) -> NSImage? {
        guard let image = pixels(source, in: folder, width: width) else { return nil }
        return NSImage(cgImage: image, size: CGSize(width: CGFloat(image.width) / 2, height: CGFloat(image.height) / 2))
    }

    /// The same picture read off the main thread, for a page that draws it once it is ready.
    @concurrent static func pixelsLater(_ source: String, in folder: URL?, width: CGFloat) async -> CGImage? {
        pixels(source, in: folder, width: width)
    }

    private static func pixels(_ source: String, in folder: URL?, width: CGFloat) -> CGImage? {
        guard let url = source.hasPrefix("/") ? URL(fileURLWithPath: source) : folder?.appendingPathComponent(source),
              let facts = try? url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey]),
              facts.isRegularFile == true, (facts.fileSize ?? .max) < 40_000_000 else { return nil }
        let key = "\(url.path)|\(facts.contentModificationDate?.timeIntervalSince1970 ?? 0)|\(Int(width))"
        if let hit = pictures.object(forKey: key) { return hit.value }
        guard let file = CGImageSourceCreateWithURL(url as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(file, 0, [kCGImageSourceCreateThumbnailFromImageAlways: true,
                                                                       kCGImageSourceThumbnailMaxPixelSize: width * 2,
                                                                       kCGImageSourceCreateThumbnailWithTransform: true] as CFDictionary)
        else { return nil }
        pictures.setObject(Box(image), forKey: key, cost: image.width * image.height * 4)
        return image
    }

    private final class Box<Value: Sendable>: Sendable { let value: Value; init(_ value: Value) { self.value = value } }
    /// The texts of a few busy conversations, and their lines.
    private static let blockCache = SharedCache<Box<[Block]>>(countLimit: 500)
    private static let inlineCache = SharedCache<Box<AttributedString>>(countLimit: 4000)
    /// Pictures by the bytes they take once drawn.
    private static let pictures = SharedCache<Box<CGImage>>(totalCostLimit: 128 << 20)

    private static func parse(_ source: String) -> [Block] {
        var out: [Block] = []
        var paragraph: [String] = []
        var quote: [String] = []
        var code: [String]? = nil
        var inItem = false
        func flush() {
            if !paragraph.isEmpty { out.append(.text(joined(paragraph))); paragraph = [] }
            if !quote.isEmpty { out.append(.quote(joined(quote))); quote = [] }
        }
        let lines = lines(source)
        var next = 0
        while next < lines.count {
            let line = lines[next]
            next += 1
            let bare = line.trimmingCharacters(in: .whitespaces)
            if isFence(line.utf8) {
                if let open = code { out.append(.code(open.joined(separator: "\n"))); code = nil }
                else { flush(); code = []; inItem = false }
                continue
            }
            if code != nil { code?.append(line); continue }
            if next < lines.count, let head = cells(line), isRule(lines[next], columns: head.count) {
                flush()
                inItem = false
                next += 1
                var rows: [[String]] = []
                while next < lines.count, let row = cells(lines[next]) {
                    rows.append(head.indices.map { row.indices.contains($0) ? row[$0] : "" })
                    next += 1
                }
                out.append(.table(head: head, rows: rows))
                continue
            }
            let hashes = line.prefix(while: { $0 == "#" }).count
            if bare.count >= 3, Set(bare).count == 1, "-*_".contains(bare.first!) {
                flush()
                inItem = false
                out.append(.rule)
            } else if let (text, marker) = listItem(bare) {
                flush()
                inItem = true
                let indent = line.prefix(while: { $0 == " " || $0 == "\t" }).reduce(0) { $0 + ($1 == "\t" ? 4 : 1) }
                out.append(.item(text, marker, level: min(indent / 2, 4)))
            } else if hashes > 0, hashes <= 6, line.dropFirst(hashes).hasPrefix(" ") {
                flush()
                inItem = false
                out.append(.heading(hashes, String(line.dropFirst(hashes + 1))))
            } else if bare.hasPrefix(">") {
                if quote.isEmpty { flush() }
                inItem = false
                quote.append(bare.dropFirst().trimmingCharacters(in: .whitespaces))
            } else if isBlank(line.utf8) {
                flush()
                inItem = false
            } else if inItem, case .item(let text, let marker, let level)? = out.last {
                out[out.count - 1] = .item(joined([text, bare]), marker, level: level)
            } else {
                if !quote.isEmpty { flush() }
                paragraph.append(line)
            }
        }
        if let open = code { out.append(.code(open.joined(separator: "\n"))) }
        flush()
        return out
    }

    /// A paragraph's lines: a line someone broke short stays broken, one wrapped at a file's margin flows on.
    private static func joined(_ lines: [String]) -> String {
        lines.dropFirst().reduce(lines.first ?? "") { text, line in
            let last = text.split(separator: "\n", omittingEmptySubsequences: false).last?.count ?? 0
            return text + (last > 70 ? " " : "\n") + line
        }
    }

    /// A table row's cells: "| a | b |", where "\\|" is a bar inside a cell. Nil when the line is no row.
    private static func cells(_ line: String) -> [String]? {
        let bare = line.trimmingCharacters(in: .whitespaces)
        guard bare.count > 1, bare.hasPrefix("|"), bare.hasSuffix("|") else { return nil }
        let bar = "\u{0}"
        return bare.dropFirst().dropLast().replacingOccurrences(of: "\\|", with: bar).components(separatedBy: "|")
            .map { $0.replacingOccurrences(of: bar, with: "|").trimmingCharacters(in: .whitespaces) }
    }

    /// The line under a table's head: "|---|:--:|".
    private static func isRule(_ line: String, columns: Int) -> Bool {
        guard let cells = cells(line), cells.count == columns else { return false }
        return cells.allSatisfy { $0.contains("-") && $0.allSatisfy { "-: ".contains($0) } }
    }

    /// "- [ ] x", "- [x] x", "- x", "* x" or "1. x" as a list item's text and its marker.
    private static func listItem(_ line: String) -> (String, Marker)? {
        for marker in ["- ", "* ", "+ "] where line.hasPrefix(marker) {
            let rest = String(line.dropFirst(2))
            if rest.hasPrefix("[ ] ") { return (String(rest.dropFirst(4)), .box(false)) }
            if rest.lowercased().hasPrefix("[x] ") { return (String(rest.dropFirst(4)), .box(true)) }
            return (rest, .bullet)
        }
        if let end = line.firstIndex(where: { $0 == "." || $0 == ")" }), end != line.startIndex,
           line[..<end].allSatisfy(\.isNumber), line[..<end].count <= 3, line[line.index(after: end)...].hasPrefix(" ") {
            return (String(line[line.index(end, offsetBy: 2)...]), .number(String(line[..<end])))
        }
        return nil
    }
}

/// A markdown table in a page: its head in small grey type, a line between rows, on a faint ground. The reader draws
/// its tables to the same measures.
struct MarkdownTable: View {
    let head: [String]
    let rows: [[String]]

    var body: some View {
        Grid(alignment: .topLeading, horizontalSpacing: MarkdownStyle.Table.columnGap, verticalSpacing: 0) {
            GridRow {
                ForEach(head.indices, id: \.self) { column in
                    Text(Markdown.inline(head[column])).font(MarkdownStyle.text(MarkdownStyle.Table.headSize, weight: .medium)).foregroundStyle(Ink.tertiary)
                        .padding(.vertical, MarkdownStyle.Table.cellPadding)
                }
            }
            ForEach(rows.indices, id: \.self) { row in
                Rectangle().fill(Ink.line).frame(height: 1).gridCellUnsizedAxes(.horizontal)
                GridRow {
                    ForEach(head.indices, id: \.self) { column in
                        cell(rows[row][column]).padding(.vertical, MarkdownStyle.Table.cellPadding)
                    }
                }
            }
        }
        .padding(.horizontal, MarkdownStyle.Table.inset)
        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
    }

    @ViewBuilder
    private func cell(_ text: String) -> some View {
        if let image = Markdown.image(text) {
            MarkdownPicture(alt: image.alt, source: image.source, width: 240)
        } else {
            Text(Markdown.inline(text)).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// An image in markdown, at most `width` wide, or its alt text when it can't be read.
struct MarkdownPicture: View {
    let alt: String
    let source: String
    var folder: URL?
    let width: CGFloat
    /// The picture once read, off the main thread; nil while it is read, and when it can't be.
    @State private var image: CGImage?
    @State private var read = false

    var body: some View {
        Group {
            if let image {
                Image(image, scale: 2, label: Text(alt.isEmpty ? "Image" : alt))
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: min(width, CGFloat(image.width) / 2), alignment: .leading)
                    .clipShape(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous).strokeBorder(Ink.line))
            } else if read {
                Label(alt.isEmpty ? "An image that can’t be shown" : alt, systemImage: "photo")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
        }
        .task(id: source) {
            image = await Markdown.pixelsLater(source, in: folder, width: width)
            read = true
        }
    }
}
