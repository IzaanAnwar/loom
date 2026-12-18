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
