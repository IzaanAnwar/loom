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
        if let hit = blockCache.object(forKey: source as NSString) { return hit.value }
        let blocks = parse(source)
        blockCache.setObject(Box(blocks), forKey: source as NSString)
        return blocks
    }

    /// Whether a text's blocks are parsed already.
    static func isParsed(_ source: String) -> Bool { blockCache.object(forKey: source as NSString) != nil }

    /// A block's inline markdown (bold, italics, code, links) as styled text, parsed once.
    static func inline(_ text: String) -> AttributedString {
        if let hit = inlineCache.object(forKey: text as NSString) { return hit.value }
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        let parsed = (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
        inlineCache.setObject(Box(parsed), forKey: text as NSString)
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
        let key = "\(url.path)|\(facts.contentModificationDate?.timeIntervalSince1970 ?? 0)|\(Int(width))" as NSString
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
    private static let blockCache = SharedCache<NSString, Box<[Block]>>(countLimit: 500)
    private static let inlineCache = SharedCache<NSString, Box<AttributedString>>(countLimit: 4000)
    /// Pictures by the bytes they take once drawn.
    private static let pictures = SharedCache<NSString, Box<CGImage>>(totalCostLimit: 128 << 20)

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
        let lines = source.components(separatedBy: "\n")
        var next = 0
        while next < lines.count {
            let line = lines[next]
            next += 1
            let bare = line.trimmingCharacters(in: .whitespaces)
            if bare.hasPrefix("```") {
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
            } else if bare.isEmpty {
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

/// How markdown looks, one table for both layouts: text in a page (`MarkdownText`) and a document in the reader
/// (`MarkdownReader`), so a heading, a list or a code block reads the same in each.
nonisolated enum MarkdownStyle {
    /// The widest a line of text runs.
    static let measure: CGFloat = 720
    static let blockSpacing: CGFloat = 6
    static let listIndent: CGFloat = 16
    static let markerGap: CGFloat = 8
    static let codeSize: CGFloat = 12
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
        guard inDocument else { return (level <= 2 ? 15 : 13, .semibold, 6) }
        switch level {
        case 1: return (22, .semibold, 4)
        case 2: return (17, .semibold, 14)
        default: return (15, .semibold, 14)
        }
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
                    Text(Markdown.inline(head[column])).font(.system(size: MarkdownStyle.Table.headSize, weight: .medium)).foregroundStyle(Ink.tertiary)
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
