// Board state and actions adapted from OpenBoard's AppModel and AppModel+Tasks (MIT). See THIRD_PARTY_NOTICES.md.
import Foundation
import Observation

/// A plan lane. Moving a card between lanes changes its plan; its stage comes only from facts.
enum Lane: String, CaseIterable, Identifiable, Hashable {
    case now, next, later

    var id: String { rawValue }
    var title: String { rawValue.capitalized }

    var symbol: String {
        switch self {
        case .now: "circle.lefthalf.filled"
        case .next: "circle.dashed"
        case .later: "moon.zzz"
        }
    }

    func moved(by offset: Int) -> Lane? {
        let all = Lane.allCases
        guard let index = all.firstIndex(of: self), all.indices.contains(index + offset) else { return nil }
        return all[index + offset]
    }
}

/// The stages a card can show, in the order work goes through them.
let stageOrder = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod", "cancelled"]

/// One card on a board: a shared item or a local agent item, in one shape for lanes, filters and progress.
struct BoardItem: Identifiable, Hashable {
    enum Kind: Hashable { case shared, agent }

    let kind: Kind
    let id: String
    let title: String
    let stage: String
    let lane: Lane
    let rank: Double
    let assignee: String?
    let labels: [String]
    /// The item it is part of (its parent): the module it belongs to.
    let module: String?
    let repo: String?
    let ended: String?
    let isArchived: Bool
    let isDone: Bool
    let pr: AgentCard.PullRequest?
    /// The open ask waiting on it, owner only: merge_gate, gate, review, approval or decision.
    let ask: String?
    /// The live session on it and how it is doing.
    let health: SessionHealth?
    /// When it reached its stage (agent items).
    let stageSince: Date?
    /// The shared item an agent item carries out.
    let sharedID: String?

    var selection: TodayModel.Selection {
        kind == .shared ? .shared(id) : .agent(id)
    }

    /// The link that opens it from chat or a session: `loom://work/<id>` for both kinds.
    var link: String { "loom://work/\(id)" }

    /// A short id to show: the local key, or the shared id's last characters.
    var shortID: String {
        kind == .agent ? id : "S-" + String(id.suffix(5))
    }

    init(_ card: SharedCard) {
        kind = .shared
        id = card.id
        title = card.title
        stage = card.stage
        lane = Lane(rawValue: card.horizon) ?? .now
        rank = Double(card.rank)
        assignee = card.assignee
        labels = card.labels
        module = card.parent
        repo = card.repo
        ended = card.ended
        isArchived = card.archivedAt != nil
        isDone = card.ended == "closed" || card.stage == "in_prod"
        pr = nil
        ask = card.ask
        health = card.health
        stageSince = nil
        sharedID = nil
    }

    init(_ card: AgentCard) {
        kind = .agent
        id = card.id
        title = card.title
        stage = card.stage
        lane = card.horizon.flatMap(Lane.init(rawValue:)) ?? .now
        rank = card.planRank ?? .infinity
        // The session on it shows as its health, not as an owner chip: on this laptop every item is the owner's.
        assignee = nil
        labels = card.areas ?? []
        module = card.parentID
        repo = card.repo
        ended = card.state == "cancelled" ? "cancelled" : nil
        isArchived = false
        isDone = card.state == "done" || card.stage == "in_prod"
        pr = card.pr
        ask = card.ask
        health = card.health
        stageSince = card.stageSince?.loomDate
        sharedID = card.sharedID
    }
}

/// A space's look: its colors, light or dark sidebar, how solid the tint is, grain and icon. Kept on this Mac.
struct SpaceStyle: Codable, Equatable {
    var colors: [String]
    var mode: ThemeMode
    /// 0 to 100.
    var intensity: Int
    /// 0 to 100.
    var grain: Int
    var icon: String

    static func standard(for key: String) -> SpaceStyle {
        let hsb = HSB(Palette.color(named: key))
        return SpaceStyle(colors: [hsb.hex], mode: .auto, intensity: 40, grain: 20, icon: "")
    }
}

enum ThemeMode: String, Codable, CaseIterable, Hashable {
    case auto, light, dark
}

/// The shell's own state: spaces, filters, the sidebar and what is being edited. Kept apart from the data model so
/// a page added later touches neither.
@MainActor
@Observable
final class Shell {
    var spaces: [Space] = []
    /// The space the boards and pages show; nil is every space.
    var spaceKey: String? {
        didSet { UserDefaults.standard.set(spaceKey, forKey: SettingKey.lastSpace) }
    }
    var styles: [String: SpaceStyle] = [:]
    var isSidebarVisible = true
    var editingThemeKey: String?
    /// The item whose title is being edited in place.
    var renaming: TodayModel.Selection?
    var links: [LinkedWork] = []

    var assigneeFilter: Set<String> = []
    var labelFilter: Set<String> = []
    var moduleFilter: String?
    var stageFilter: Set<String> = []
    /// The board shows archived items only, instead of the open ones.
    var showsArchived = false

    init() {
        spaceKey = UserDefaults.standard.string(forKey: SettingKey.lastSpace)
        if let data = UserDefaults.standard.data(forKey: SettingKey.spaceStyles),
           let saved = try? JSONDecoder().decode([String: SpaceStyle].self, from: data) {
            styles = saved
        }
    }

    var space: Space? { spaces.first { $0.key == spaceKey } }

    func style(of key: String?) -> SpaceStyle? {
        guard let key else { return nil }
        return styles[key] ?? .standard(for: key)
    }

    func saveStyle(_ style: SpaceStyle, for key: String) {
        styles[key] = style
        if let data = try? JSONEncoder().encode(styles) {
            UserDefaults.standard.set(data, forKey: SettingKey.spaceStyles)
        }
    }

    var hasFilters: Bool {
        !assigneeFilter.isEmpty || !labelFilter.isEmpty || moduleFilter != nil || !stageFilter.isEmpty || showsArchived
    }

    func clearFilters() {
        assigneeFilter = []
        labelFilter = []
        moduleFilter = nil
        stageFilter = []
        showsArchived = false
    }

    func inSpace(_ item: BoardItem) -> Bool {
        guard let space else { return true }
        return space.holds(item.repo)
    }

    func matches(_ item: BoardItem) -> Bool {
        if !inSpace(item) { return false }
        if !assigneeFilter.isEmpty, !assigneeFilter.contains(item.assignee ?? "") { return false }
        if !labelFilter.isEmpty, labelFilter.isDisjoint(with: item.labels) { return false }
        if let moduleFilter, item.module != moduleFilter { return false }
        if !stageFilter.isEmpty, !stageFilter.contains(item.stage) { return false }
        return true
    }
}

/// A JSON value for operations that tell a left-out field from a null one.
enum JSONArg: Encodable {
    case string(String)
    case strings([String])
    case bool(Bool)
    case null

    func encode(to encoder: Encoder) throws {
        var box = encoder.singleValueContainer()
        switch self {
        case .string(let value): try box.encode(value)
        case .strings(let value): try box.encode(value)
        case .bool(let value): try box.encode(value)
        case .null: try box.encodeNil()
        }
    }

    static func optional(_ value: String?) -> JSONArg {
        value.map(JSONArg.string) ?? .null
    }
}

private struct Ignored: Decodable {}

extension TodayModel {
    // MARK: Board items

    var sharedItems: [BoardItem] { shared.map(BoardItem.init) }
    var agentItems: [BoardItem] { agents.map(BoardItem.init) }

    /// The board the current page shows.
    var boardItems: [BoardItem] {
        page == .agents ? agentItems : sharedItems.filter { $0.isArchived == shell.showsArchived }
    }

    func items(in lane: Lane) -> [BoardItem] {
        boardItems.filter { $0.lane == lane && shell.matches($0) }
            .sorted { ($0.rank, $0.id) < ($1.rank, $1.id) }
    }

    var selectedItem: BoardItem? {
        switch selection {
        case .shared(let id): sharedItems.first { $0.id == id }
        case .agent(let id): agentItems.first { $0.id == id }
        case nil: nil
        }
    }

    /// One group of the board's list: a module with its parts, or the items in none.
    struct ListGroup: Identifiable {
        let id: String
        let title: String
        let items: [BoardItem]
        var shipped: Int { items.filter(\.isDone).count }
    }

    /// The board's list: grouped by module, groups with the most left to ship first, each sorted closest to shipping.
    var listGroups: [ListGroup] {
        let items = boardItems.filter(shell.matches)
        let progress = { (item: BoardItem) in stageOrder.firstIndex(of: item.stage) ?? 0 }
        let groups = Dictionary(grouping: items) { $0.module ?? "" }
        return groups.map { key, members in
            ListGroup(id: key, title: key.isEmpty ? "No module" : title(ofShared: key) ?? key,
                      items: members.sorted { (progress($0), $1.id) > (progress($1), $0.id) })
        }
        .sorted { ($0.id.isEmpty ? 1 : 0, $0.title) < ($1.id.isEmpty ? 1 : 0, $1.title) }
    }

    /// Asks the app to open an item in its own window.
    func openWindow(_ selection: Selection) {
        windowRequest = selection
    }

    /// Copy for an agent: the item's id, title, stage, what it waits on and its links, as Markdown to paste into a
    /// session.
    func agentBrief(for item: BoardItem) -> String {
        var lines = ["**\(item.id)**: \(item.title)", "", "- Stage: \(StageTrack.name(item.stage)) (from facts)", "- Plan: \(item.lane.title)"]
        if let ask = item.ask { lines.append("- Waits on: the owner (\(CardFoot.askWords(ask).lowercased()))") }
        if let health = item.health { lines.append("- Session: \(health.words)") }
        if let pr = item.pr { lines.append("- PR: \(pr.url.absoluteString) (\(pr.words))") }
        if let shared = item.sharedID { lines.append("- Carries out: \(shared)") }
        lines.append("- Link: \(item.link)")
        lines.append("- Show it: `loom work show \(item.id)`")
        return lines.joined(separator: "\n")
    }

    func title(ofShared id: String?) -> String? {
        guard let id else { return nil }
        return shared.first { $0.id == id }?.title
    }

    /// Every label on the shared board, for filters and the Labels page.
    var allLabels: [String] {
        Array(Set(boardItems.flatMap(\.labels))).sorted()
    }

    var allAssignees: [String] {
        Array(Set(boardItems.compactMap(\.assignee))).sorted()
    }

    /// The items that have parts under them: each is a module with its children.
    var modules: [BoardItem] {
        let parents = Set(boardItems.compactMap(\.module))
        return boardItems.filter { parents.contains($0.id) }
    }

    // MARK: Loading

    func loadSpaces() async {
        guard let client else { return }
        do {
            shell.spaces = try await client.call("spaces.list")
            if let key = shell.spaceKey, !shell.spaces.contains(where: { $0.key == key }) { shell.spaceKey = nil }
        } catch {
            self.error = error.localizedDescription
        }
    }

    func loadLinks(_ id: String) async {
        guard let client else { return }
        do {
            let links: [LinkedWork] = try await client.call("shared.links", args: ["id": id])
            if case .shared(id) = selection { shell.links = links }
        } catch {
            shell.links = []
        }
    }

    // MARK: Plan and order (never a stage)

    /// Moves an item into `lane`, before `target` or at the lane's end.
    func move(_ item: BoardItem, to lane: Lane, before target: String?) async {
        guard item.id != target else { return }
        let args: [String: JSONArg] = ["id": .string(item.id), "before": .optional(target), "horizon": .string(lane.rawValue)]
        if item.kind == .shared {
            await perform("shared.order", args)
            await reloadShared()
        } else {
            await perform("agent.order", args)
            await refresh()
        }
    }

    func canMoveSelection(by offset: Int) -> Bool {
        selectedItem?.lane.moved(by: offset) != nil && selectedItem?.ended == nil
    }

    /// ⌘] and ⌘[: the selected card to the next or previous plan lane.
    func moveSelection(by offset: Int) {
        guard let item = selectedItem, let lane = item.lane.moved(by: offset) else { return }
        Task { await move(item, to: lane, before: nil) }
    }

    // MARK: Editing

    func rename(_ selection: Selection, to title: String) async {
        let title = title.trimmingCharacters(in: .whitespacesAndNewlines)
        shell.renaming = nil
        guard !title.isEmpty else { return }
        switch selection {
        case .shared(let id):
            guard shared.first(where: { $0.id == id })?.title != title else { return }
            await editShared(id, ["title": .string(title)])
        case .agent(let id):
            guard agents.first(where: { $0.id == id })?.title != title else { return }
            await perform("agent.edit", ["id": .string(id), "title": .string(title)])
            await refresh()
            if self.selection == selection { select(selection) }
        }
    }

    func editShared(_ id: String, _ fields: [String: JSONArg]) async {
        var args = fields
        args["id"] = .string(id)
        await perform("shared.edit", args)
        await reloadShared()
    }

    func toggleLabel(_ label: String, on item: BoardItem) async {
        guard item.kind == .shared else { return }
        var labels = Set(item.labels)
        if labels.contains(label) { labels.remove(label) } else { labels.insert(label) }
        await editShared(item.id, ["labels": .strings(labels.sorted())])
    }

    func comment(on id: String, text: String) async -> Bool {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return false }
        let done = await perform("shared.comment", ["id": .string(id), "text": .string(text)])
        await reloadShared()
        return done
    }

    func setArchived(_ id: String, _ archived: Bool) async {
        await perform("shared.archive", ["id": .string(id), "archived": .bool(archived)])
        if archived, case .shared(id) = selection { select(nil) }
        await reloadShared()
    }

    @discardableResult
    private func perform(_ name: String, _ args: [String: JSONArg]) async -> Bool {
        guard let client else { return false }
        do {
            let _: Ignored = try await client.call(name, arguments: args)
            return true
        } catch {
            self.error = error.localizedDescription
            return false
        }
    }
}
