import SwiftUI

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

/// One card on a board: a shared item or a local agent item, in one shape for lanes, filters and progress.
struct BoardItem: Identifiable, Hashable {
    enum Kind: Hashable { case shared, agent }

    let kind: Kind
    let id: String
    let title: String
    /// The item as people call it.
    let short: String
    let stage: String
    /// Where a local item sits; nothing for a planned, finished or shared one.
    let place: Place?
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
    /// The open ask waiting on it, owner only: merge_gate, gate, review, approval or decision; and what it asks.
    let ask: String?
    let askName: String?
    /// The live session on it and how it is doing.
    let health: SessionHealth?
    /// When it reached its stage (agent items).
    let stageSince: Date?
    /// When it finished, for a finished agent item.
    let finishedAt: Date?
    /// The shared item an agent item carries out.
    let sharedID: String?
    /// Started, no session on it, nothing moved for a week, and not snoozed: Work's Stale list.
    var isStale = false
    /// Snoozed until this day.
    var snoozedUntil: String?
    /// Blocked by hand: Unblock lifts it.
    var isBlocked = false
    /// Its line's or card's one tooltip, made once with the item rather than on every draw.
    private(set) var tooltip = ""

    var selection: TodayModel.Selection {
        kind == .shared ? .shared(id) : .agent(id)
    }

    /// The link that opens it from chat or a session: `loom://work/<id>` for both kinds.
    var link: String { "loom://work/\(id)" }

    /// The id people use: a local item's key. A shared item goes by its title.
    var shortID: String? { kind == .agent ? id : nil }

    init(_ card: SharedCard) {
        kind = .shared
        id = card.id
        title = card.title
        short = card.short
        stage = card.stage
        place = nil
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
        askName = nil
        health = card.health
        stageSince = nil
        finishedAt = nil
        sharedID = nil
        tooltip = tooltipWords
    }

    init(_ card: AgentCard) {
        kind = .agent
        id = card.id
        title = card.title
        short = card.short
        stage = card.stage
        place = card.place
        lane = card.horizon.flatMap(Lane.init(rawValue:)) ?? .now
        rank = card.planRank ?? .infinity
        // The session on it shows as its health, not as an owner chip: on this laptop every item is the owner's.
        assignee = nil
        labels = card.areas ?? []
        module = card.parentID
        repo = card.repo
        ended = card.state == "cancelled" ? "cancelled" : nil
        isArchived = false
        isDone = card.isDone
        pr = card.pr
        ask = card.ask
        askName = card.askName
        health = card.health
        stageSince = card.stageSince?.loomDate
        finishedAt = card.finishedAt
        sharedID = card.sharedID
        isStale = card.stale == true
        snoozedUntil = card.snoozedUntil
        isBlocked = card.blocked == true
        tooltip = tooltipWords
    }
}

/// The shell's own state: repos, filters, the sidebar and what is being edited. Kept apart from the data model so
/// a page added later touches neither.
@MainActor
@Observable
final class Shell {
    /// Where its choices are kept: the app's defaults, or a test's own.
    private let defaults: UserDefaults
    var spaces: [Space] = []
    /// The space the boards and pages show; nil is every space.
    var spaceKey: String? {
        didSet { defaults.set(spaceKey, for: .lastSpace) }
    }
    /// Whether the sidebar shows; ⌃⌘S and the bar's button hide and show it.
    var sidebarShown = true {
        didSet { defaults.set(sidebarShown, for: .sidebarShown) }
    }
    /// The window fills the screen: the traffic lights are gone, so nothing makes room for them.
    var fullScreen = false
    /// The sidebar row just clicked, lit at once while its page is built on the next pass.
    var heading: String?
    /// The sidebar holds the keyboard: a page it opens leaves the keys there, so ↓ goes on to the next place.
    var keysInSidebar = false
    /// Counts Return or → in the sidebar: each one moves the keyboard into the page.
    var pageKeys = 0
    /// How Work groups its items, and whether as a list or as columns. It opens on what changed since he looked:
    /// agents move the work, so what he needs is what needs him, what moved and what is stuck.
    var grouping: Grouping = .changes {
        didSet { defaults.set(grouping.rawValue, for: .workGrouping) }
    }
    var layout: WorkLayout = .list {
        didSet { defaults.set(layout.rawValue, for: .workLayout) }
    }
    /// The status groups folded shut on Work, by id: what moves stays open.
    var folded: Set<String> = Set([Place.notMoving.rawValue, WorkGroup.notStarted, WorkGroup.unchanged, WorkGroup.sharedDone] + WorkSince.Reason.allCases.map { WorkGroup.stuck($0) })
    /// When the owner last left Work: Since You Looked shows what moved after it. It stays put while Work is open, so
    /// nothing changes group under his eyes, and moves on when he leaves. On the first launch his first look is now.
    private(set) var lookedAt: Date

    /// Marks everything up to now as seen.
    func leftWork() {
        lookedAt = .now
        defaults.set(lookedAt, for: .workLookedAt)
    }

    /// The item whose title is being edited in place.
    var renaming: TodayModel.Selection?

    var assigneeFilter: Set<String> = []
    var labelFilter: Set<String> = []
    var moduleFilter: String?
    var stageFilter: Set<String> = []
    /// The board shows archived items only, instead of the open ones.
    var showsArchived = false
    /// Work shows only the items with an ask waiting on the owner (⇧⌘A).
    var asksOnly = false
    /// Work shows only the stale items, to triage them.
    var staleOnly = false
    /// The items picked for one act on them all.
    var picks = WorkPicks()
    /// The card the arrow keys are on, on the board.
    var focus: String?
    /// An agent or helper the owner asked to stop, waiting for him to confirm.
    var stopping: StopRequest?
    /// The small form an item lever opens: who to give it to, a reason, a day, a QA check.
    var itemSheet: ItemSheet?

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        if let looked = defaults.object(for: .workLookedAt) as? Date {
            lookedAt = looked
        } else {
            lookedAt = .now
            defaults.set(lookedAt, for: .workLookedAt)
        }
        spaceKey = defaults.object(for: .lastSpace) as? String
        sidebarShown = defaults.object(for: .sidebarShown) as? Bool ?? true
        grouping = defaults.option(.workGrouping, or: Grouping.changes)
        layout = defaults.option(.workLayout, or: WorkLayout.list)
    }

    /// Work's groups: where each item sits, its plan, the team's shared items, or what finished.
    enum Grouping: String, CaseIterable, Identifiable {
        case changes, status, plan, shared, finished

        var id: Self { self }
        var title: String {
            switch self {
            case .changes: "Since You Looked"
            case .status: "Status"
            case .plan: "Now, Next, Later"
            case .shared: "Shared with the Team"
            case .finished: "Finished"
            }
        }
    }

    var space: Space? { spaces.first { $0.key == spaceKey } }

    var hasFilters: Bool {
        !assigneeFilter.isEmpty || !labelFilter.isEmpty || moduleFilter != nil || !stageFilter.isEmpty || showsArchived || asksOnly || staleOnly
    }

    /// The filters that narrow the page, in words: "label vcs", "assigned to kai", "module ITEM-868", "in In review".
    var filterWords: [String] {
        var words: [String] = []
        if !labelFilter.isEmpty { words.append((labelFilter.count == 1 ? "label " : "labels ") + labelFilter.sorted().map { "“\($0)”" }.joined(separator: ", ")) }
        if !assigneeFilter.isEmpty { words.append("assigned to " + assigneeFilter.sorted().joined(separator: ", ")) }
        if let moduleFilter { words.append("module \(moduleFilter)") }
        if !stageFilter.isEmpty { words.append("in " + stageFilter.sorted().map(StageTrack.name).joined(separator: ", ")) }
        return words
    }

    /// The Group menu's title: the repo, and how many filters narrow it, so an empty page never hides why.
    var filterSummary: String {
        let count = filterWords.count + (showsArchived ? 1 : 0) + (asksOnly ? 1 : 0) + (staleOnly ? 1 : 0)
        return [space?.name ?? "All repos", count > 0 ? plural(count, "filter") : nil].compactMap { $0 }.joined(separator: " · ")
    }

    /// Why nothing shows: "No open item in infra matches label vcs."
    var nothingMatches: String {
        let place = space.map { " in \($0.name)" } ?? ""
        let filters = filterWords.joined(separator: ", ")
        let asks = asksOnly ? (filters.isEmpty ? " asks you" : " asks you and") : ""
        if staleOnly { return "No stale item\(place): every started item moved in the last week or has a session on it." }
        return "No \(showsArchived ? "archived" : "open") item\(place)\(asks)\(filters.isEmpty ? "" : " matches \(filters)")."
    }

    func clearFilters() {
        assigneeFilter = []
        labelFilter = []
        moduleFilter = nil
        stageFilter = []
        showsArchived = false
        asksOnly = false
        staleOnly = false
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
        if asksOnly, item.ask == nil { return false }
        if staleOnly, !item.isStale { return false }
        return true
    }
}

/// A JSON value for operations that tell a left-out field from a null one.
nonisolated enum JSONArg: Encodable, Sendable {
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

extension TodayModel {
    // MARK: Board items

    /// What Work shows: the team's shared items, or this Mac's.
    var boardItems: [BoardItem] {
        shell.grouping == .shared ? sharedItems.filter { $0.isArchived == shell.showsArchived } : agentItems
    }

    func items(in lane: Lane) -> [BoardItem] {
        boardItems.filter { $0.lane == lane && shell.matches($0) }
            .sorted { ($0.rank, $0.id) < ($1.rank, $1.id) }
    }

    var selectedItem: BoardItem? { selection.flatMap(item) }

    func item(_ selection: Selection) -> BoardItem? {
        switch selection {
        case .shared(let id): sharedItems.first { $0.id == id }
        case .agent(let id): agentItems.first { $0.id == id }
        }
    }

    /// Repos by the names Work shows: without the start most of them share ("acme-web-app" is "app" beside
    /// "acme-web-api").
    static func shortNames(of repoList: [String]) -> [String: String] {
        let repos = Set(repoList)
        var names: [String: String] = [:]
        for repo in repos {
            let starts = repo.indices.filter { repo[$0] == "-" }.map { repo[...$0] }
            let shared = starts.last { start in repos.filter { $0.hasPrefix(start) }.count > 1 && start.count < repo.count }
            names[repo] = shared.map { String(repo.dropFirst($0.count)) } ?? repo
        }
        return names
    }

    /// Asks the app to open an item in its own window.
    func openWindow(_ selection: Selection) {
        windowRequest = selection
    }

    /// Copy for an agent: the item's id, title, stage, what it waits on and its links, as Markdown to paste into a
    /// session.
    func agentBrief(for item: BoardItem) -> String {
        var lines = ["**\(item.id)**: \(item.title)", "", "- Stage: \(StageTrack.name(item.stage)) (from facts)", "- Plan: \(item.lane.title)"]
        if item.ask != nil { lines.append("- Waits on: the owner (\(item.askName ?? "an answer"))") }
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

    /// Every label on the shared board, for its filter.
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
            shell.spaces = try await client.call(.spacesList)
            if let key = shell.spaceKey, !shell.spaces.contains(where: { $0.key == key }) { shell.spaceKey = nil }
        } catch {
            self.error = error.localizedDescription
        }
    }

    // MARK: Plan and order (never a stage)

    /// Moves an item into `lane`, before `target` or at the lane's end. It shows there once loom took the move.
    func move(_ item: BoardItem, to lane: Lane, before target: String?) async {
        guard item.id != target else { return }
        let args: [String: JSONArg] = ["id": .string(item.id), "before": .optional(target), "horizon": .string(lane.rawValue)]
        if item.kind == .shared {
            if let card: SharedCard = await run(.sharedOrder, args, on: item.id) { keep(card) }
        } else if let work: MovedWork = await run(.agentOrder, args, on: item.id), let index = agents.firstIndex(where: { $0.id == item.id }) {
            agents[index].horizon = work.horizon
            agents[index].planRank = work.planRank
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
            guard agents.first(where: { $0.id == id })?.title != title,
                  let _: MovedWork = await run(.agentEdit, ["id": JSONArg.string(id), "title": .string(title)], on: id),
                  let index = agents.firstIndex(where: { $0.id == id }) else { return }
            agents[index].title = title
        }
    }

    @discardableResult
    func editShared(_ id: String, _ fields: [String: JSONArg]) async -> Bool {
        var args = fields
        args["id"] = .string(id)
        guard let card: SharedCard = await run(.sharedEdit, args, on: id) else { return false }
        keep(card)
        return true
    }

    func toggleLabel(_ label: String, on item: BoardItem) async {
        guard item.kind == .shared else { return }
        var labels = Set(item.labels)
        if labels.contains(label) { labels.remove(label) } else { labels.insert(label) }
        await editShared(item.id, ["labels": .strings(labels.sorted())])
    }

    func comment(on id: String, text: String) async -> Bool {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, let card: SharedCard = await run(.sharedComment, ["id": JSONArg.string(id), "text": .string(text)], on: id) else { return false }
        keep(card)
        return true
    }

    func setArchived(_ id: String, _ archived: Bool) async {
        guard let card: SharedCard = await run(.sharedArchive, ["id": JSONArg.string(id), "archived": .bool(archived)], on: id) else { return }
        keep(card)
        notice = archived ? "Archived" : "Restored"
        if archived, case .shared(id) = selection { select(nil) }
    }

    /// A shared item as the hub answered a change to it, in place of the copy on the page.
    func keep(_ card: SharedCard) {
        if let index = shared.firstIndex(where: { $0.id == card.id }) { shared[index] = card } else { shared.append(card) }
    }
}

/// The plan an item has after a move or a rename: the part of the item the page shows at once.
private nonisolated struct MovedWork: Decodable, Sendable {
    let horizon: String?
    let planRank: Double?

    enum CodingKeys: String, CodingKey {
        case horizon
        case planRank = "plan_rank"
    }
}
