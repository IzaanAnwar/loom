// Shared pieces of loom's native pages (CER-789): a JSON value for the page operations' answers, a loader that keeps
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

/// One page's answer from loom's core: loaded on appear, refreshed every few seconds while the page is open, and
/// after each action. An action's failure shows as the page's error; nothing is retried silently.
@MainActor
@Observable
final class PageData {
    let operation: String
    var args: JSON
    private(set) var value: JSON?
    var error: String?
    private(set) var acting = false
    var notice: String?

    init(_ operation: String, args: JSON = [:]) {
        self.operation = operation
        self.args = args
    }

    func load(_ model: TodayModel) async {
        guard let client = model.client else { return }
        do {
            value = try await client.call(operation, arguments: args)
            error = nil
        } catch {
            self.error = error.localizedDescription
        }
    }

    /// Calls a page operation and reloads; true when it went through.
    @discardableResult
    func act(_ model: TodayModel, _ operation: String, _ args: JSON, done: String? = nil) async -> Bool {
        guard let client = model.client, !acting else { return false }
        acting = true
        defer { acting = false }
        do {
            let _: JSON = try await client.call(operation, arguments: args)
            notice = done
            error = nil
            await load(model)
            return true
        } catch {
            self.error = error.localizedDescription
            return false
        }
    }

    /// Calls an operation and hands back its answer without reloading.
    func fetch(_ model: TodayModel, _ operation: String, _ args: JSON) async -> JSON? {
        guard let client = model.client else { return nil }
        do {
            return try await client.call(operation, arguments: args)
        } catch {
            self.error = error.localizedDescription
            return nil
        }
    }
}

extension View {
    /// Loads `data` now and again every `every` seconds while the view is shown, and whenever `key` changes.
    func keepsFresh(_ data: PageData, _ model: TodayModel, every seconds: Double = 8, key: String = "") -> some View {
        task(id: "\(key)|\(model.client != nil)") {
            while !Task.isCancelled {
                await data.load(model)
                try? await Task.sleep(for: .seconds(seconds))
            }
        }
    }

    /// A quiet panel, in light and dark.
    func pagePanel() -> some View {
        padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.secondary.opacity(0.07), in: RoundedRectangle(cornerRadius: 9))
    }
}

/// A page's frame: its body once loaded, its error, or a spinner; with a bottom bar for a notice or an error after
/// an action.
struct PageBody<Content: View>: View {
    let data: PageData
    let title: String
    @ViewBuilder var content: (JSON) -> Content

    var body: some View {
        Group {
            if let value = data.value {
                content(value)
            } else if let error = data.error {
                ContentUnavailableView("Can’t load \(title)", systemImage: "exclamationmark.triangle", description: Text(error))
            } else {
                ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .safeAreaInset(edge: .bottom) {
            if data.value != nil, let message = data.error ?? data.notice {
                HStack {
                    Label(message, systemImage: data.error == nil ? "checkmark.circle" : "exclamationmark.circle")
                        .foregroundStyle(data.error == nil ? Color.secondary : Color.orange)
                    Spacer()
                    Button("Dismiss") { data.error = nil; data.notice = nil }
                }
                .padding(10)
                .background(.bar)
            }
        }
        .navigationTitle(title)
    }
}

/// A heading with an optional count, as Today's.
struct PageHeading: View {
    let title: String
    var count: Int? = nil
    var detail: String? = nil

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text(title).font(.title3.weight(.semibold))
            if let count, count > 0 { Text("\(count)").foregroundStyle(.secondary).monospacedDigit() }
            Spacer()
            if let detail { Text(detail).font(.caption).foregroundStyle(.secondary) }
        }
        .padding(.top, 4)
    }
}

/// Says a list is empty in plain words, instead of guessing.
struct EmptyLine: View {
    let text: String
    init(_ text: String) { self.text = text }
    var body: some View { Text(text).foregroundStyle(.secondary).padding(.vertical, 2) }
}

/// A small coloured label: a stage, a state, a gate.
struct StateChip: View {
    let text: String
    var tint: Color = .secondary

    init(_ text: String, tint: Color = .secondary) {
        self.text = text
        self.tint = tint
    }

    var body: some View {
        Text(text.words)
            .font(.caption.weight(.medium))
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .foregroundStyle(tint == .secondary ? Color.secondary : tint)
            .background(tint.opacity(0.14), in: Capsule())
    }

    /// A stage's colour: shipped green, in review blue, waiting orange, stopped red.
    static func stage(_ stage: String?) -> StateChip {
        let stage = stage ?? "unknown"
        let tint: Color = switch stage {
        case "in_prod", "qa_verified", "done", "merged", "success", "passed", "green", "answered": .green
        case "in_pr", "on_qa", "in_review", "building", "in_progress", "running", "pending": .blue
        case "blocked", "failed", "failure", "red", "lost", "error", "cancelled", "dropped": .red
        case "open", "waiting", "queued", "todo", "planned": .orange
        default: .secondary
        }
        return StateChip(stage, tint: tint)
    }
}

/// "3 min ago" from a loom timestamp, or nothing.
struct Ago: View {
    let value: JSON
    var body: some View {
        if let date = value.date {
            Text(date, format: .relative(presentation: .named)).font(.caption).foregroundStyle(.secondary)
        }
    }
}

/// A number with what it counts, for a row of tiles.
struct PageStat: View {
    let label: String
    let value: String
    var note: String? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value).font(.title2.weight(.semibold)).monospacedDigit()
            Text(label).font(.caption).foregroundStyle(.secondary)
            if let note { Text(note).font(.caption2).foregroundStyle(.tertiary) }
        }
        .frame(minWidth: 110, alignment: .leading)
        .pagePanel()
    }
}

/// Markdown as the reader sees it: headings, lists, tables, links and code, selectable.
struct MarkdownText: View {
    let source: String
    init(_ source: String) { self.source = source }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { entry in
                block(entry.element)
            }
        }
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private enum Block {
        case heading(Int, String), code(String), text(String), item(String, checked: Bool?)
        case table(head: [String], rows: [[String]])
    }

    private var blocks: [Block] {
        var out: [Block] = []
        var paragraph: [String] = []
        var code: [String]? = nil
        func flush() {
            if !paragraph.isEmpty { out.append(.text(paragraph.joined(separator: "\n"))); paragraph = [] }
        }
        let lines = source.components(separatedBy: "\n")
        var next = 0
        while next < lines.count {
            let line = lines[next]
            next += 1
            if code == nil, next < lines.count, let head = Self.cells(line), Self.isRule(lines[next], columns: head.count) {
                flush()
                next += 1
                var rows: [[String]] = []
                while next < lines.count, let row = Self.cells(lines[next]) {
                    rows.append(head.indices.map { row.indices.contains($0) ? row[$0] : "" })
                    next += 1
                }
                out.append(.table(head: head, rows: rows))
                continue
            }
            if line.hasPrefix("```") {
                if let open = code { out.append(.code(open.joined(separator: "\n"))); code = nil }
                else { flush(); code = [] }
                continue
            }
            if code != nil { code?.append(line); continue }
            let hashes = line.prefix(while: { $0 == "#" }).count
            let bare = line.trimmingCharacters(in: .whitespaces)
            if let item = Self.listItem(bare) {
                flush()
                out.append(item)
            } else if hashes > 0, hashes <= 6, line.dropFirst(hashes).hasPrefix(" ") {
                flush()
                out.append(.heading(hashes, String(line.dropFirst(hashes + 1))))
            } else if line.trimmingCharacters(in: .whitespaces).isEmpty {
                flush()
            } else {
                paragraph.append(line)
            }
        }
        if let open = code { out.append(.code(open.joined(separator: "\n"))) }
        flush()
        return out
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

    /// "- [ ] x", "- [x] x", "- x", "* x" or "1. x" as a list item; a checkbox item says whether it is checked.
    private static func listItem(_ line: String) -> Block? {
        for marker in ["- ", "* ", "+ "] where line.hasPrefix(marker) {
            let rest = String(line.dropFirst(2))
            if rest.hasPrefix("[ ] ") { return .item(String(rest.dropFirst(4)), checked: false) }
            if rest.lowercased().hasPrefix("[x] ") { return .item(String(rest.dropFirst(4)), checked: true) }
            return .item(rest, checked: nil)
        }
        if let dot = line.firstIndex(of: "."), line[..<dot].allSatisfy(\.isNumber), !line[..<dot].isEmpty,
           line[line.index(after: dot)...].hasPrefix(" ") {
            return .item(String(line[line.index(dot, offsetBy: 2)...]), checked: nil)
        }
        return nil
    }

    @ViewBuilder
    private func block(_ block: Block) -> some View {
        switch block {
        case .item(let text, let checked):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if let checked {
                    Image(systemName: checked ? "checkmark.square.fill" : "square")
                        .foregroundStyle(checked ? Ink.ok : Ink.tertiary)
                        .accessibilityLabel(checked ? "Done" : "Not done")
                } else {
                    Text("•").foregroundStyle(Ink.tertiary)
                }
                Text(inline(text)).fixedSize(horizontal: false, vertical: true)
            }
        case .heading(let level, let text):
            Text(inline(text)).font(level <= 2 ? TextStyle.headline : TextStyle.body.weight(.semibold))
                .padding(.top, 6)
        case .code(let text):
            ScrollView(.horizontal) {
                Text(text).font(.system(.callout, design: .monospaced)).padding(8)
            }
            .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 6))
        case .text(let text):
            Text(inline(text)).fixedSize(horizontal: false, vertical: true)
        case .table(let head, let rows):
            table(head: head, rows: rows)
        }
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
                        Text(inline(rows[row][column])).fixedSize(horizontal: false, vertical: true).padding(.vertical, 6)
                    }
                }
            }
        }
        .padding(.horizontal, 12)
        .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.grouped))
        .padding(.vertical, 2)
    }

    private func inline(_ text: String) -> AttributedString {
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: text, options: options)) ?? AttributedString(text)
    }
}

/// A row with a title and the facts beside it, as the board's lists.
struct FactRow<Trailing: View>: View {
    let title: String
    var subtitle: String? = nil
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).lineLimit(2)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
            }
            Spacer(minLength: 8)
            trailing()
        }
        .padding(.vertical, 4)
        .contentShape(Rectangle())
    }
}

/// Opens an item's full page from any page: the id, as a link.
struct ItemLink: View {
    let id: String
    var title: String? = nil
    @Environment(\.openItem) private var openItem

    var body: some View {
        Button {
            openItem(id)
        } label: {
            if let title { Text("\(title) · \(id)") } else { Text(id).monospaced() }
        }
        .buttonStyle(.link)
        .help("Open \(id)")
    }
}

private struct OpenItemKey: EnvironmentKey {
    static let defaultValue: @MainActor (String) -> Void = { _ in }
}

extension EnvironmentValues {
    /// Opens an item's full page (`WorkPage`) in a sheet over the current page.
    var openItem: @MainActor (String) -> Void {
        get { self[OpenItemKey.self] }
        set { self[OpenItemKey.self] = newValue }
    }
}

/// Lets a page open items: wraps it so `ItemLink` and `openItem` show `WorkPage` in a sheet.
struct ItemHost<Content: View>: View {
    let model: TodayModel
    @ViewBuilder var content: () -> Content
    @State private var open: OpenID?

    private struct OpenID: Identifiable { let id: String }

    var body: some View {
        content()
            .environment(\.openItem, { open = OpenID(id: $0) })
            .sheet(item: $open) { item in
                WorkPage(model: model, id: item.id)
                    .frame(minWidth: 760, idealWidth: 900, minHeight: 560, idealHeight: 720)
            }
    }
}

/// Segmented tabs at a page's top.
struct PageTabs<Tab: Hashable & CaseIterable & RawRepresentable>: View where Tab.RawValue == String, Tab.AllCases: RandomAccessCollection {
    @Binding var tab: Tab

    var body: some View {
        Picker("View", selection: $tab) {
            ForEach(Tab.allCases, id: \.self) { Text($0.rawValue).tag($0) }
        }
        .labelsHidden()
        .pickerStyle(.segmented)
        .fixedSize()
    }
}

/// A short count of something, "1 item" or "3 items".
func plural(_ count: Int, _ noun: String) -> String {
    "\(count) \(noun)\(count == 1 ? "" : "s")"
}

/// Hours as "45 min", "3.5 h" or "2.1 d".
func hours(_ value: Double?) -> String {
    guard let value else { return "—" }
    if value < 1 { return "\(Int((value * 60).rounded())) min" }
    if value < 48 { return String(format: "%.1f h", value) }
    return String(format: "%.1f d", value / 24)
}
