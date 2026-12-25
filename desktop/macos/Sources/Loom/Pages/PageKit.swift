// Shared pieces of loom's native pages: a JSON value for the page operations' answers, a loader that keeps
// a page fresh, and the small views every page uses. Layout follows OpenBoard's calm, dense lists (MIT); see
// THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Any JSON a page operation returns. Pages read the fields they show; a field the core adds later is ignored.
nonisolated enum JSON: Codable, Hashable, Sendable {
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

/// What a page reads first: its operation and arguments. A view and the read-ahead that opens it both take it from
/// the view's own `reading`, so what is read ahead is the key the view asks for.
nonisolated struct PageRead: Equatable, Sendable {
    let operation: LoomOp
    let args: JSON

    init(_ operation: LoomOp, _ args: JSON = [:]) {
        self.operation = operation
        self.args = args
    }
}

/// One page's answer from loom's core: loaded on appear, again every few seconds while the page is open and something
/// happened in loom, and after each action. An action's failure stays until it is dismissed or an action works; a refresh that fails says so
/// and clears itself once one works.
@MainActor
@Observable
final class PageData {
    let operation: LoomOp
    var args: JSON
    private(set) var value: JSON? {
        didSet { revision += 1 }
    }
    /// Counts the answers that changed `value`, for views that derive their state from it once per answer.
    private(set) var revision = 0
    /// The arguments `value` answers.
    private var shown: JSON?
    /// Why the last action failed.
    var error: String?
    /// Why the last load failed.
    private(set) var loadError: String?
    /// The actions under way, so a second Return or click sends nothing twice. Different actions never wait for each
    /// other.
    private var running: Set<JSON> = []

    init(_ operation: LoomOp, args: JSON = [:]) {
        self.operation = operation
        self.args = args
    }

    /// A page's data with its last answer in place, so a view that comes back, or was read ahead, draws at once.
    convenience init(_ operation: LoomOp, args: JSON = [:], answered model: TodayModel) {
        self.init(operation, args: args)
        if let last = model.answers[Self.key(operation, args)] {
            value = last
            shown = args
        }
    }

    convenience init(_ read: PageRead, answered model: TodayModel) {
        self.init(read.operation, args: read.args, answered: model)
    }

    /// Reads an answer ahead into the window's answers, waiting no longer than `limit`, and hands it back: what a click
    /// opens can then draw whole in its first frame, and what is slower than that opens with its loading mark instead
    /// of a blank.
    @discardableResult
    static func readAhead(_ model: TodayModel, _ operation: LoomOp, args: JSON, limit: Duration = .milliseconds(500)) async -> JSON? {
        let key = key(operation, args)
        guard model.answers[key] == nil, let client = model.caller(for: operation) else { return model.answers[key] }
        // A pointer passing the same row again joins the read already under way rather than sending a second.
        let reading = Self.readsAhead[key] ?? Task { @MainActor in
            if let answer: JSON = try? await client.call(operation, arguments: args) { model.answers[key] = answer }
            Self.readsAhead[key] = nil
        }
        Self.readsAhead[key] = reading
        let waiting = Task { try? await Task.sleep(for: limit) }
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await reading.value }
            group.addTask { await waiting.value }
            await group.next()
            waiting.cancel()
        }
        return model.answers[key]
    }

    /// Takes the window's last answer for the arguments asked when what shows answers other ones, or nothing shows:
    /// a view drawn for an answer read ahead draws it in its first frame.
    func seed(_ model: TodayModel) {
        guard value == nil || shown != args, let last = model.answers[Self.key(operation, args)] else { return }
        value = last
        shown = args
    }

    private static func key(_ operation: LoomOp, _ args: JSON) -> JSON { ["operation": .string(operation.rawValue), "args": args] }

    /// The reads ahead under way, by what they read.
    private static var readsAhead: [JSON: Task<Void, Never>] = [:]

    func load(_ model: TodayModel) async {
        guard let client = model.caller(for: operation) else { return }
        let asked = args
        let key = Self.key(operation, asked)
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

    /// Calls a page operation; true once loom took it and the page read its answer again, so it shows what it did.
    @discardableResult
    func act(_ model: TodayModel, _ operation: LoomOp, _ args: JSON, done: String? = nil) async -> Bool {
        let call: JSON = ["operation": .string(operation.rawValue), "args": args]
        guard let client = model.caller(for: operation) else { return false }
        guard running.insert(call).inserted else {
            model.notice = "Still saving your last change"
            return false
        }
        defer { running.remove(call) }
        do {
            let _: JSON = try await client.call(operation, arguments: args)
            error = nil
            if let done { model.notice = done }
            model.readAgain()
            await load(model)
            return true
        } catch {
            self.error = error.localizedDescription
            model.failure = TodayModel.Failure(on: nil, text: error.localizedDescription)
            return false
        }
    }

    /// Calls an operation and hands back its answer without reloading. A failure is kept in `error` for a sheet to
    /// show in place, and goes to the window's foot.
    func fetch(_ model: TodayModel, _ operation: LoomOp, _ args: JSON) async -> JSON? {
        guard let client = model.caller(for: operation) else { return nil }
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
    /// Shows the last answer the window has for `data` at once, then loads it now and whenever `key` changes; while
    /// the view is shown, again at most every `every` seconds, and only when something happened in loom since.
    func keepsFresh(_ data: PageData, _ model: TodayModel, every seconds: Double = 8, key: String = "") -> some View {
        onAppear { data.seed(model) }
        .onChange(of: data.args) { data.seed(model) }
        .task(id: "\(key)|\(model.client != nil)") {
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
                .background(Capsule().fill(Ink.card).elevation(.raised))
                .overlay(Capsule().strokeBorder(Ink.line))
                .padding(12)
                .allowsHitTesting(false)
        }
    }
}

/// "3m" from a loom timestamp, or nothing.
struct Ago: View {
    let value: JSON
    var body: some View {
        if let date = value.date {
            Text(age(date)).font(TextStyle.caption).foregroundStyle(Ink.tertiary).lineLimit(1)
                .help(Clock.dayAndTime(date))
        }
    }
}


private nonisolated struct OpenItemKey: EnvironmentKey {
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
nonisolated func plural(_ count: Int, _ noun: String, _ many: String? = nil) -> String {
    "\(count.formatted()) \(count == 1 ? noun : many ?? noun + "s")"
}

/// A large number in a few characters, "410K" or "2.1M", the same in every region, or a dash for none.
nonisolated func short(_ value: Double?) -> String {
    guard let value else { return "—" }
    return value.formatted(.number.notation(.compactName).locale(Locale(identifier: "en_US")))
}

extension TodayModel {
    /// An item by its title and id, or the id alone when it is not among the agent items here.
    func named(_ id: String) -> String { agents.first { $0.id == id }.map { "\($0.title) · \(id)" } ?? id }
}

/// Hours as a measure, in the units ages use: "45m", "3.5h", "2.1d".
nonisolated func hours(_ value: Double?) -> String {
    guard let value else { return "—" }
    if value < 1 { return "\(Int((value * 60).rounded()))m" }
    if value < 48 { return String(format: "%.1fh", value) }
    return String(format: "%.1fd", value / 24)
}
