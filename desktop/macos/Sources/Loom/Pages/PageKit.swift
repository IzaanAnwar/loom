// Shared pieces of loom's native pages: a JSON value for the page operations' answers, a loader that keeps
// a page fresh, and the small views every page uses. Layout follows OpenBoard's calm, dense lists (MIT); see
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Any JSON a page operation returns. Pages read the fields they show; a field the core adds later is ignored.
enum JSON: Codable, Hashable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSON])
    case object([String: JSON])

    init(from decoder: Decoder) throws {
        let one = try decoder.singleValueContainer()
        if one.decodeNil() { self = .null }
        else if let value = try? one.decode(Bool.self) { self = .bool(value) }
        else if let value = try? one.decode(Double.self) { self = .number(value) }
        else if let value = try? one.decode(String.self) { self = .string(value) }
        else if let value = try? one.decode([JSON].self) { self = .array(value) }
        else { self = .object(try one.decode([String: JSON].self)) }
    }

    func encode(to encoder: Encoder) throws {
        var one = encoder.singleValueContainer()
        switch self {
        case .null: try one.encodeNil()
        case .bool(let value): try one.encode(value)
        case .number(let value): try one.encode(value)
        case .string(let value): try one.encode(value)
        case .array(let value): try one.encode(value)
        case .object(let value): try one.encode(value)
        }
    }

    subscript(key: String) -> JSON {
        if case .object(let fields) = self { return fields[key] ?? .null }
        return .null
    }

    subscript(index: Int) -> JSON {
        if case .array(let items) = self, items.indices.contains(index) { return items[index] }
        return .null
    }

    var isNull: Bool { self == .null }
    var array: [JSON] { if case .array(let items) = self { return items } else { return [] } }
    var object: [String: JSON] { if case .object(let fields) = self { return fields } else { return [:] } }
    /// Object entries sorted by key, for stable lists.
    var entries: [(key: String, value: JSON)] { object.sorted { $0.key < $1.key }.map { (key: $0.key, value: $0.value) } }
    var bool: Bool { if case .bool(let value) = self { return value } else { return false } }
    var double: Double? {
        switch self {
        case .number(let value): value
        case .string(let value): Double(value)
        default: nil
        }
    }
    var int: Int? { double.map { Int($0) } }
    var string: String? {
        switch self {
        case .string(let value): value
        case .number(let value): value.rounded() == value ? String(Int(value)) : String(format: "%.2f", value)
        case .bool(let value): value ? "yes" : "no"
        default: nil
        }
    }
    /// The text to show: the string, or a dash for nothing.
    var text: String { string ?? "—" }
    var date: Date? { string?.loomDate }
    var count: Int { array.isEmpty ? object.count : array.count }

    static func args(_ fields: [String: JSON?]) -> JSON {
        .object(fields.compactMapValues { $0 })
    }
}

extension JSON: ExpressibleByStringLiteral, ExpressibleByIntegerLiteral, ExpressibleByBooleanLiteral,
    ExpressibleByDictionaryLiteral, ExpressibleByArrayLiteral, ExpressibleByFloatLiteral {
    init(stringLiteral value: String) { self = .string(value) }
    init(integerLiteral value: Int) { self = .number(Double(value)) }
    init(floatLiteral value: Double) { self = .number(value) }
    init(booleanLiteral value: Bool) { self = .bool(value) }
    init(dictionaryLiteral elements: (String, JSON)...) { self = .object(Dictionary(elements, uniquingKeysWith: { $1 })) }
    init(arrayLiteral elements: JSON...) { self = .array(elements) }
}

extension Optional where Wrapped == String {
    /// A text argument, or nothing when it is empty.
    var json: JSON? {
        guard let self, !self.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return .string(self)
    }
}

/// One page's answer from loom's core: loaded on appear, again every few seconds while the page is open and something
/// happened in loom, and after each action. An action's failure stays until it is dismissed or an action works; a refresh that fails says so
/// and clears itself once one works.
@MainActor
@Observable
final class PageData {
    let operation: String
    var args: JSON
    private(set) var value: JSON?
    /// The arguments `value` answers.
    private var shown: JSON?
    /// Why the last action failed.
    var error: String?
    /// Why the last load failed.
    private(set) var loadError: String?
    /// The actions under way, so a second Return or click sends nothing twice. Different actions never wait for each
    /// other.
    private var running: Set<JSON> = []

    init(_ operation: String, args: JSON = [:]) {
        self.operation = operation
        self.args = args
    }

    func load(_ model: TodayModel) async {
        guard let client = model.client else { return }
        let asked = args
        let key: JSON = ["operation": .string(operation), "args": asked]
        if shown != asked, let last = model.answers[key] {
            value = last
            shown = asked
        }
        do {
            let answer: JSON = try await client.call(operation, arguments: asked)
            model.answers[key] = answer
            guard asked == args else { return }
            if value != answer { value = answer }
            shown = asked
            loadError = nil
        } catch {
            if asked == args { loadError = error.localizedDescription }
        }
    }

    /// Calls a page operation; true once loom took it. The page reads its answer again behind it.
    @discardableResult
    func act(_ model: TodayModel, _ operation: String, _ args: JSON, done: String? = nil) async -> Bool {
        let call: JSON = ["operation": .string(operation), "args": args]
        guard let client = model.client else { return false }
        guard running.insert(call).inserted else {
            model.notice = "Still saving your last change"
            return false
        }
        defer { running.remove(call) }
        do {
            let _: JSON = try await client.call(operation, arguments: args)
            error = nil
            if let done { model.notice = done }
            Task { await load(model) }
            model.readAgain()
            return true
        } catch {
            self.error = error.localizedDescription
            model.failure = TodayModel.Failure(on: nil, text: error.localizedDescription)
            return false
        }
    }

    /// Calls an operation and hands back its answer without reloading. A failure is kept in `error` for a sheet to
    /// show in place, and goes to the window's foot.
    func fetch(_ model: TodayModel, _ operation: String, _ args: JSON) async -> JSON? {
        guard let client = model.client else { return nil }
        do {
            return try await client.call(operation, arguments: args)
        } catch {
            self.error = error.localizedDescription
            model.failure = TodayModel.Failure(on: nil, text: error.localizedDescription)
            return nil
        }
    }
}

extension View {
    /// Loads `data` now and whenever `key` changes; while the view is shown, again at most every `every` seconds, and
    /// only when something happened in loom since.
    func keepsFresh(_ data: PageData, _ model: TodayModel, every seconds: Double = 8, key: String = "") -> some View {
        task(id: "\(key)|\(model.client != nil)") {
            var read: Int?
            while !Task.isCancelled {
                if read != model.refreshCount {
                    read = model.refreshCount
                    await data.load(model)
                }
                try? await Task.sleep(for: .seconds(seconds))
            }
        }
    }
}

/// A page's content once loaded, why it can't load, or a spinner. What an action did, or why it failed, shows at the
/// window's foot (`PageData.act` hands it to the window); a reload that fails says so here, over the content, which
/// stays.
struct PageBody<Content: View>: View {
    let data: PageData
    let title: String
    @ViewBuilder var content: (JSON) -> Content

    var body: some View {
        Group {
            if let value = data.value {
                content(value)
            } else if let error = data.loadError {
                ErrorState(title: "Can’t load \(title)", reason: error)
            } else {
                LoadingMark()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: data.value == nil ? .center : .topLeading)
        .overlay(alignment: .bottom) { note }
    }

    @ViewBuilder
    private var note: some View {
        if data.value != nil, let error = data.loadError {
            Label("Not up to date: \(error)", systemImage: "arrow.clockwise.circle")
                .font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(2)
                .padding(.horizontal, 12).padding(.vertical, 7)
                .background(Capsule().fill(Ink.card).shadow(color: .black.opacity(0.1), radius: 8, y: 3))
                .overlay(Capsule().strokeBorder(Ink.line))
                .padding(12)
                .allowsHitTesting(false)
        }
    }
}

/// A scrolling page: its sections from the top, at a width that is comfortable to read, with the same margins on
/// every page.

/// A heading with an optional count and a quiet note on the right.

/// Says a list is empty in plain words, instead of guessing.
struct EmptyLine: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View {
        Text(text).font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.vertical, 2).fixedSize(horizontal: false, vertical: true)
    }
}

/// A state as a quiet word beside a row: no pill and no colour, except red for what failed.
struct StateWord: View {
    let text: String
    var isBad = false

    init(_ text: String, isBad: Bool = false) {
        self.text = text
        self.isBad = isBad
    }

    /// A state loom records ("in_pr", "qa_verified", "running") as a person says it; nothing for one that says nothing.
    init?(state: String?) {
        guard let state, !state.isEmpty, !["none", "unknown"].contains(state) else { return nil }
        self.init(PlainWords.state(state), isBad: PlainWords.failed(state))
    }

    /// A pull request's CI, or nothing before it reports.
    init?(ci: String?) {
        switch ci {
        case "success": self.init("CI passed")
        case "failure": self.init("CI failed", isBad: true)
        case "pending": self.init("CI running")
        default: return nil
        }
    }

    /// A pull request's review, or nothing before one.
    init?(review: String?) {
        switch review {
        case "approved": self.init("Approved")
        case "changes_requested": self.init("Changes asked for")
        case "commented": self.init("Commented")
        default: return nil
        }
    }


    var body: some View {
        Text(text).font(.system(size: 12)).foregroundStyle(isBad ? Ink.bad : Ink.tertiary).lineLimit(1).fixedSize()
    }
}

/// "3 minutes ago" from a loom timestamp, or nothing.
struct Ago: View {
    let value: JSON
    var body: some View {
        if let date = value.date {
            Text(date, format: .relative(presentation: .named)).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
                .help(date.formatted(date: .abbreviated, time: .shortened))
        }
    }
}

/// A number with what it counts, for a row of tiles.

extension EnvironmentValues {
    /// Markdown shown as a document of its own (the Docs reader), not inside a message.
    @Entry var readsAsDocument = false
    /// The folder a document's relative image paths start from.
    @Entry var markdownFolder: URL?
}

/// Markdown as the reader sees it: headings, lists, quotes, tables, links and code, selectable, its lines no wider
/// than is comfortable to read.
struct MarkdownText: View {
    let source: String
    @Environment(\.readsAsDocument) private var isDocument
    @Environment(\.markdownFolder) private var folder
    init(_ source: String) { self.source = source }

    private static let measure: CGFloat = 720

    /// Texts up to this long are parsed and laid out whole where they are shown. A longer one shows its start at
    /// once, is parsed whole off the main thread, and is laid out a block at a time as it scrolls into view: a
    /// 15,000-character text costs a screenful when it opens, not the whole text.
    private nonisolated static let parsedAtOnce = 2000
    /// A long text once it is parsed whole.
    @State private var whole: (source: String, blocks: [Block])?

    var body: some View {
        let blocks = whole?.source == source ? whole?.blocks ?? [] : Self.shownAtOnce(source)
        Group {
            if source.count > Self.parsedAtOnce {
                LazyVStack(alignment: .leading, spacing: 6) { rows(blocks) }
            } else {
                VStack(alignment: .leading, spacing: 6) { rows(blocks) }
            }
        }
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: source) {
            guard source.count > Self.parsedAtOnce, whole?.source != source else { return }
            whole = (source, await Self.parsedApart(source))
        }
    }

    private func rows(_ blocks: [Block]) -> some View {
        ForEach(blocks.indices, id: \.self) { block(blocks[$0]) }
    }

    private enum Marker: Sendable { case bullet, number(String), box(Bool) }

    private enum Block: Sendable {
        case heading(Int, String), code(String), text(String), quote(String), rule
        case item(String, Marker, level: Int)
        case table(head: [String], rows: [[String]])
    }

    /// Parsed once per text: a conversation redraws its messages often, and parsing is the slow part.
    private final class Box<Value> { let value: Value; init(_ value: Value) { self.value = value } }
    private nonisolated(unsafe) static let parsedCache = NSCache<NSString, Box<[Block]>>()
    private nonisolated(unsafe) static let inlineCache = NSCache<NSString, Box<AttributedString>>()

    private nonisolated static func parsed(_ source: String) -> [Block] {
        if let hit = parsedCache.object(forKey: source as NSString) { return hit.value }
        let blocks = parse(source)
        parsedCache.setObject(Box(blocks), forKey: source as NSString)
        return blocks
    }

    /// What shows at once: a short text, or a long one parsed before, whole; else the start of a long one, cut at a
    /// paragraph, which is what the first screen holds.
    private static func shownAtOnce(_ source: String) -> [Block] {
        guard source.count > parsedAtOnce, parsedCache.object(forKey: source as NSString) == nil else { return parsed(source) }
        let cut = source.prefix(parsedAtOnce)
        return parsed(cut.range(of: "\n\n", options: .backwards).map { String(cut[..<$0.lowerBound]) } ?? String(cut))
    }

    /// A long text parsed whole off the main thread, its inline styles too, so laying it out only measures.
    private nonisolated static func parsedApart(_ source: String) async -> [Block] {
        let blocks = parsed(source)
        for block in blocks {
            switch block {
            case .heading(_, let text), .text(let text), .quote(let text), .item(let text, _, _): _ = styled(text)
            case .table(let head, let rows): (head + rows.joined()).forEach { _ = styled($0) }
            case .code, .rule: break
            }
        }
        return blocks
    }

    private nonisolated static func parse(_ source: String) -> [Block] {
        var out: [Block] = []
        var paragraph: [String] = []
        var quote: [String] = []
        var code: [String]? = nil
        var inItem = false
        func flush() {
            if !paragraph.isEmpty { out.append(.text(Self.joined(paragraph))); paragraph = [] }
            if !quote.isEmpty { out.append(.quote(Self.joined(quote))); quote = [] }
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
            if next < lines.count, let head = Self.cells(line), Self.isRule(lines[next], columns: head.count) {
                flush()
                inItem = false
                next += 1
                var rows: [[String]] = []
                while next < lines.count, let row = Self.cells(lines[next]) {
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
            } else if let (text, marker) = Self.listItem(bare) {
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
                out[out.count - 1] = .item(Self.joined([text, bare]), marker, level: level)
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
    private nonisolated static func joined(_ lines: [String]) -> String {
        lines.dropFirst().reduce(lines.first ?? "") { text, line in
            let last = text.split(separator: "\n", omittingEmptySubsequences: false).last?.count ?? 0
            return text + (last > 70 ? " " : "\n") + line
        }
    }

    /// A table row's cells: "| a | b |", where "\\|" is a bar inside a cell. Nil when the line is no row.
    private nonisolated static func cells(_ line: String) -> [String]? {
        let bare = line.trimmingCharacters(in: .whitespaces)
        guard bare.count > 1, bare.hasPrefix("|"), bare.hasSuffix("|") else { return nil }
        let bar = "\u{0}"
        return bare.dropFirst().dropLast().replacingOccurrences(of: "\\|", with: bar).components(separatedBy: "|")
            .map { $0.replacingOccurrences(of: bar, with: "|").trimmingCharacters(in: .whitespaces) }
    }

    /// The line under a table's head: "|---|:--:|".
    private nonisolated static func isRule(_ line: String, columns: Int) -> Bool {
        guard let cells = cells(line), cells.count == columns else { return false }
        return cells.allSatisfy { $0.contains("-") && $0.allSatisfy { "-: ".contains($0) } }
    }

    /// "- [ ] x", "- [x] x", "- x", "* x" or "1. x" as a list item's text and its marker.
    private nonisolated static func listItem(_ line: String) -> (String, Marker)? {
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

    @ViewBuilder
    private func block(_ block: Block) -> some View {
        switch block {
        case .item(let text, let marker, let level):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                switch marker {
                case .bullet: Text("•").foregroundStyle(Ink.tertiary)
                case .number(let number): Text("\(number).").monospacedDigit().foregroundStyle(Ink.tertiary)
                case .box(let checked):
                    Image(systemName: checked ? "checkmark.square.fill" : "square")
                        .foregroundStyle(checked ? Ink.ok : Ink.tertiary)
                        .accessibilityLabel(checked ? "Done" : "Not done")
                }
                Text(inline(text)).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, CGFloat(level) * 16)
            .frame(maxWidth: Self.measure, alignment: .leading)
        case .heading(let level, let text):
            Text(inline(text)).font(headingFont(level)).tracking(isDocument && level == 1 ? -0.3 : 0)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, isDocument ? (level == 1 ? 4 : 14) : 6)
                .accessibilityAddTraits(.isHeader)
        case .code(let text):
            ScrollView(.horizontal) {
                Text(text).font(.system(size: 12, design: .monospaced)).padding(8)
            }
            .background(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous).fill(Ink.fill))
            .overlay(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous).strokeBorder(Ink.line))
        case .text(let text) where Self.image(text) != nil:
            picture(text, width: Self.measure)
        case .text(let text):
            Text(inline(text)).fixedSize(horizontal: false, vertical: true).frame(maxWidth: Self.measure, alignment: .leading)
        case .quote(let text):
            Text(inline(text)).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Capsule().fill(Ink.strongLine).frame(width: 3) }
                .frame(maxWidth: Self.measure, alignment: .leading)
        case .rule:
            Rectangle().fill(Ink.line).frame(height: 1).padding(.vertical, 4)
        case .table(let head, let rows):
            table(head: head, rows: rows)
        }
    }

    /// A document reads with a larger title and section heads; a message keeps them close to its text.
    private func headingFont(_ level: Int) -> Font {
        guard isDocument else { return level <= 2 ? TextStyle.title : TextStyle.headline }
        switch level {
        case 1: return TextStyle.display
        case 2: return .system(size: 17, weight: .semibold)
        default: return TextStyle.title
        }
    }

    /// "![alt](path)" alone: its alt text and where the image is.
    private nonisolated static func image(_ text: String) -> (alt: String, source: String)? {
        let bare = text.trimmingCharacters(in: .whitespaces)
        guard bare.hasPrefix("!["), bare.hasSuffix(")"), let middle = bare.range(of: "](") else { return nil }
        return (String(bare[bare.index(bare.startIndex, offsetBy: 2)..<middle.lowerBound]), String(bare[middle.upperBound..<bare.index(before: bare.endIndex)]))
    }

    /// An image from the document's folder, at most `width` wide; its alt text when it can't be read.
    @ViewBuilder
    private func picture(_ text: String, width: CGFloat) -> some View {
        let parts = Self.image(text)
        let path = parts.map { $0.source.hasPrefix("/") ? URL(fileURLWithPath: $0.source) : folder?.appendingPathComponent($0.source) } ?? nil
        if let path, let image = Self.picture(at: path) {
            Image(nsImage: image)
                .resizable()
                .scaledToFit()
                .frame(maxWidth: min(width, image.size.width), alignment: .leading)
                .clipShape(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: Radius.chip + 1, style: .continuous).strokeBorder(Ink.line))
                .accessibilityLabel(parts?.alt ?? "Image")
        } else {
            Label(parts?.alt.isEmpty == false ? parts!.alt : "An image that can’t be shown", systemImage: "photo")
                .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
        }
    }

    private nonisolated(unsafe) static let pictures = NSCache<NSURL, NSImage>()

    /// An image read from disk once, not on every redraw of the text around it.
    private static func picture(at url: URL) -> NSImage? {
        if let hit = pictures.object(forKey: url as NSURL) { return hit }
        guard let image = NSImage(contentsOf: url) else { return nil }
        pictures.setObject(image, forKey: url as NSURL)
        return image
    }

    private func table(head: [String], rows: [[String]]) -> some View {
        Grid(alignment: .topLeading, horizontalSpacing: 16, verticalSpacing: 0) {
            GridRow {
                ForEach(head.indices, id: \.self) { column in
                    Text(inline(head[column])).font(TextStyle.caption).foregroundStyle(Ink.tertiary).padding(.vertical, 6)
                }
            }
            ForEach(rows.indices, id: \.self) { row in
                Rectangle().fill(Ink.line).frame(height: 1).gridCellUnsizedAxes(.horizontal)
                GridRow {
                    ForEach(head.indices, id: \.self) { column in
                        Group {
                            if Self.image(rows[row][column]) != nil {
                                picture(rows[row][column], width: 240)
                            } else {
                                Text(inline(rows[row][column])).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .padding(.vertical, 6)
                    }
                }
            }
        }
        .padding(.horizontal, 12)
        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
        .padding(.vertical, 2)
    }

    private func inline(_ text: String) -> AttributedString { Self.styled(text) }

    /// A block's inline markdown (bold, code, links) as styled text, parsed once.
    private nonisolated static func styled(_ text: String) -> AttributedString {
        if let hit = inlineCache.object(forKey: text as NSString) { return hit.value }
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        let parsed = breakablePaths((try? AttributedString(markdown: text, options: options)) ?? AttributedString(text))
        inlineCache.setObject(Box(parsed), forKey: text as NSString)
        return parsed
    }

    /// A long path or URL breaks at any slash rather than only after its first: a line break may fall after each
    /// slash of a word over 30 characters. Links keep their text as written.
    nonisolated static func breakablePaths(_ text: AttributedString) -> AttributedString {
        guard text.characters.contains("/") else { return text }
        var out = AttributedString()
        for run in text.runs {
            var piece = AttributedString(text[run.range])
            if run.link == nil {
                let words = String(piece.characters).split(separator: " ", omittingEmptySubsequences: false).map { word in
                    word.count > 30 && word.contains("/") ? word.replacingOccurrences(of: "/", with: "/\u{200B}") : String(word)
                }
                let joined = words.joined(separator: " ")
                if joined != String(piece.characters) {
                    piece = AttributedString(joined)
                    piece.setAttributes(run.attributes)
                }
            }
            out += piece
        }
        return out
    }
}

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
            VStack(alignment: .leading, spacing: 0) {
                if isOpen { content().transition(.opacity) }
            }
            .clipped()
        }
        .geometryGroup()
    }
}

private struct OpenItemKey: EnvironmentKey {
    static let defaultValue: @MainActor (String) -> Void = { _ in }
}

extension EnvironmentValues {
    /// Opens an item in the item panel beside the page, as Today and Work do.
    var openItem: @MainActor (String) -> Void {
        get { self[OpenItemKey.self] }
        set { self[OpenItemKey.self] = newValue }
    }
}

/// Lets a page open items: an item named anywhere in it opens in the window's item panel, the one item view the app
/// has.
struct ItemHost<Content: View>: View {
    let model: TodayModel
    @ViewBuilder var content: () -> Content

    var body: some View {
        content().environment(\.openItem) { id in model.select(.agent(id)) }
    }
}

/// A short count of something, "1 item" or "3 items".
func plural(_ count: Int, _ noun: String, _ many: String? = nil) -> String {
    "\(count.formatted()) \(count == 1 ? noun : many ?? noun + "s")"
}

/// A large number in a few characters, "410K" or "2.1M", the same in every region, or a dash for none.
func short(_ value: Double?) -> String {
    guard let value else { return "—" }
    return value.formatted(.number.notation(.compactName).locale(Locale(identifier: "en_US")))
}

extension TodayModel {
    /// An item by its title and id, or the id alone when it is not among the agent items here.
    func named(_ id: String) -> String { agents.first { $0.id == id }.map { "\($0.title) · \(id)" } ?? id }
}

/// How long ago in minutes, as "38 min", "5 h" or "3 days".
func span(minutes: Int) -> String {
    if minutes < 60 { return "\(minutes) min" }
    if minutes < 48 * 60 { return "\(minutes / 60) h" }
    return plural(minutes / (24 * 60), "day")
}

/// Hours as "45 min", "3.5 h" or "2.1 d".
func hours(_ value: Double?) -> String {
    guard let value else { return "—" }
    if value < 1 { return "\(Int((value * 60).rounded())) min" }
    if value < 48 { return String(format: "%.1f h", value) }
    return String(format: "%.1f d", value / 24)
}
