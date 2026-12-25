import AppKit
import SwiftUI

/// loom in the menu bar: its mark with the Needs you count, as the Dock badge says it.
struct MenuBarMark: View {
    let model: TodayModel
    let attention: Attention
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let count = NeedsYouCount.badge(model.snapshot)
        HStack(spacing: 3) {
            Image(systemName: count == nil ? "rectangle.split.3x3" : "rectangle.split.3x3.fill")
            if let count { Text(count).monospacedDigit() }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(MenuBarMark.spoken(NeedsYouCount.of(model.snapshot)))
        .onAppear { attention.openMain = { openWindow(id: "main") } }
    }

    static func spoken(_ count: Int) -> String {
        count == 0 ? "loom: nothing needs you" : "loom: \(plural(count, "thing")) need\(count == 1 ? "s" : "") you"
    }
}

/// The menu bar's panel: what needs the owner, each row with its answer; full throttle and away; and how the agents
/// and the disk are doing. It reads what the app's model has read, plus loom's disk floor and the free space while
/// it is open.
struct MenuBarPanel: View {
    let model: TodayModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    /// Free disk in bytes, measured off the main thread while the panel is open.
    @State private var free: Int64?
    /// loom's disk floor in GB, read once each time the panel opens.
    @State private var floor: Double?

    init(model: TodayModel, free: Int64? = nil, floor: Double? = nil) {
        self.model = model
        _free = State(initialValue: free)
        _floor = State(initialValue: floor)
    }

    static let width: CGFloat = 360
    /// The left edge every row's mark, avatar or glyph, starts at.
    static let edge: CGFloat = 14

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            needs.padding(.vertical, 12)
            divider
            VStack(spacing: 6) {
                FullThrottleSwitch(model: model, compact: true)
                    .padding(.horizontal, Self.edge - 12)
                AwayLine(model: model).padding(.horizontal, Self.edge)
            }
            .padding(.vertical, 10)
            if let failure = model.failure, failure.on == nil {
                PanelFailure(model: model, text: failure.text).padding(.horizontal, Self.edge).padding(.bottom, 10)
            }
            divider
            footer.padding(.horizontal, Self.edge).padding(.vertical, 10)
        }
        .frame(width: Self.width)
        .background(Ink.window)
        .onAppear {
            model.panelShown = true
            model.readAgain()
        }
        .onDisappear { model.panelShown = false }
        .task { floor = await DiskSpace.floor(model) ?? floor }
        .task(id: model.refreshCount) {
            guard model.panelShown || free == nil else { return }
            free = await DiskSpace.measure() ?? free
        }
    }

    private var divider: some View { Rectangle().fill(Ink.line).frame(height: 1) }

    @ViewBuilder
    private var needs: some View {
        let board = model.snapshot
        let count = NeedsYouCount.of(board)
        VStack(alignment: .leading, spacing: 8) {
            header(board, count).padding(.horizontal, Self.edge)
            if let board, board.owner, board.hidden == nil {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(PanelNeeds.top(board), id: \.id) { need in
                        PanelNeedRow(model: model, need: need) { open(need.id) }
                    }
                }
                .padding(.horizontal, Self.edge - PanelNeedRow.inset)
                if count == 0 {
                    Text("Agents ask here when they are stuck.").font(TextStyle.callout).foregroundStyle(Ink.secondary)
                        .padding(.leading, Self.edge + 30)
                }
            } else if let error = model.error {
                Text(error).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(3).padding(.horizontal, Self.edge)
            } else if board != nil {
                Text("Your asks show only in the window you open yourself.").font(TextStyle.callout).foregroundStyle(Ink.secondary)
                    .padding(.horizontal, Self.edge)
            }
        }
    }

    private func header(_ board: TodaySnapshot?, _ count: Int) -> some View {
        HStack(alignment: .center, spacing: 8) {
            if board != nil, count == 0 {
                Image(systemName: "checkmark.circle.fill").font(Glyph.pane).foregroundStyle(Ink.ok).frame(width: 22)
                    .accessibilityHidden(true)
            }
            Text(headline(board, count)).font(TextStyle.headline).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            Spacer(minLength: 8)
            if count > PanelNeeds.limit {
                Button { open() } label: {
                    HStack(spacing: 3) {
                        Text("Show all \(count)")
                        Image(systemName: "chevron.right").font(Glyph.fold).accessibilityHidden(true)
                    }
                }
                .buttonStyle(.quietLink)
                .help("Opens Needs you in loom")
                .accessibilityLabel("Show all \(count) in loom")
            }
        }
    }

    private func headline(_ board: TodaySnapshot?, _ count: Int) -> String {
        guard board != nil else { return model.error == nil ? "loom is opening…" : "loom can’t read its data" }
        return count == 0 ? "Nothing needs you" : count == 1 ? "1 thing needs you" : "\(count) things need you"
    }

    private var footer: some View {
        HStack(spacing: 8) {
            facts
            Spacer(minLength: 8)
            Menu {
                Button("Settings…") {
                    openSettings()
                    NSApplication.shared.activate()
                }
                .keyboardShortcut(",")
                Divider()
                Button("Quit loom") { NSApplication.shared.terminate(nil) }
                    .keyboardShortcut("q")
            } label: {
                Label("More", systemImage: "ellipsis.circle")
            }
            .menuStyle(.button)
            .buttonStyle(.icon)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("Settings and Quit")
            .accessibilityLabel("More: Settings and Quit")
            Button("Open loom") { open() }
                .buttonStyle(PanelButtonStyle(prominent: true))
                .keyboardShortcut(.defaultAction)
                .help("Open loom’s window (↩)")
        }
    }

    /// "3 agents live · 4.8 GB free", on one line; the disk in amber under loom's floor.
    private var facts: some View {
        let live = model.liveSessions.filter { $0.endedAt == nil && $0.state != .gone }.count
        let agents = live == 0 ? "No agents live" : "\(plural(live, "agent")) live"
        let disk = free.map { DiskSpace.Reading(free: $0, floor: floor) }
        let spokenDisk = disk.map { [$0.words, $0.isLow ? $0.floorWords : nil].compactMap { $0 }.joined(separator: ", ") }
        return HStack(spacing: 0) {
            Text(agents).foregroundStyle(Ink.secondary)
            if let disk {
                Text(" · ").foregroundStyle(Ink.secondary)
                Text(disk.words).foregroundStyle(disk.isLow ? Ink.ask : Ink.secondary)
            }
        }
        .font(TextStyle.callout)
        .lineLimit(1)
        .help(disk?.floorWords ?? "")
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([agents, spokenDisk].compactMap { $0 }.joined(separator: ", "))
    }

    /// Brings loom's window forward, at an ask when given.
    private func open(_ ask: String? = nil) {
        if let ask { model.showAsk(ask) } else { model.page = .today }
        openWindow(id: "main")
        NSApplication.shared.activate()
    }
}

/// The asks the panel shows: security, prod and gates first, then the oldest.
enum PanelNeeds {
    static let limit = 3

    static func top(_ board: TodaySnapshot, limit: Int = limit) -> [Need] {
        let ranked = Need.all(board).enumerated().map { index, need in (rank(need), index, need) }
        return ranked.sorted { ($0.0, $0.1) < ($1.0, $1.1) }.prefix(limit).map(\.2)
    }

    private static func rank(_ need: Need) -> Int {
        kind(need)?.rank ?? AlertKind.allCases.count
    }

    static func kind(_ need: Need) -> AlertKind? {
        guard case .ask(let ask) = need.kind else { return nil }
        return Alerts.kind(of: ask)
    }

    /// A row's one answer in the panel. Security and prod asks, plans and merges open loom to be read first; a plain
    /// gate, a chore or a single answer goes from here.
    enum Action: Equatable {
        case approve(proof: Bool)
        case done
        case answer(String)
        case review(URL)
        case open

        init(_ need: Need) {
            switch need.kind {
            case .review(let review): self = .review(review.url)
            case .question: self = .open
            case .ask(let ask):
                let stakes = PanelNeeds.kind(need)
                if stakes == .security || stakes == .prod || ask.plan != nil || ask.isReadyToMerge { self = .open }
                else if ask.isChore { self = .done }
                else if ask.gate != nil { self = .approve(proof: ask.needsProof) }
                else if ask.options.count == 1, let only = ask.options.first { self = .answer(only) }
                else { self = .open }
            }
        }

        var title: String {
            switch self {
            case .approve: "Approve"
            case .done: "Done"
            case .answer(let option): option.replacingOccurrences(of: AskOptions.mark, with: "")
            case .review: "Review"
            case .open: "Open"
            }
        }
    }
}

/// One ask in the panel: who asked, what, its stakes and age on one line, and its answer; why an answer failed under
/// it.
private struct PanelNeedRow: View {
    let model: TodayModel
    let need: Need
    let open: () -> Void

    /// The row's hover fill reaches this far past the panel's edge column.
    static let inset: CGFloat = 6

    var body: some View {
        let action = PanelNeeds.Action(need)
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .center, spacing: 8) {
                Button(action: open) {
                    HStack(alignment: .top, spacing: 8) {
                        Avatar(name: need.from ?? "loom", size: 22).accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(need.short).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(2)
                                .fixedSize(horizontal: false, vertical: true)
                            facts
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, Self.inset)
                    .padding(.vertical, 5)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.row())
                .accessibilityLabel("\(spokenFacts): \(need.short)")
                .accessibilityHint("Opens it in loom")
                button(action)
                    .accessibilityLabel("\(spoken(action)): \(need.short)")
                    .padding(.trailing, Self.inset)
            }
            if let failure = model.failure, failure.on == need.id {
                PanelFailure(model: model, text: failure.text).padding(.leading, Self.inset + 30).padding(.trailing, Self.inset)
            }
        }
    }

    /// Security or prod, which take amber; any other gate names itself in grey.
    private var stakes: (words: String, urgent: Bool)? {
        guard case .ask(let ask) = need.kind, let kind = Alerts.kind(of: ask) else { return nil }
        let words = ask.gate != nil ? ask.kind : kind.label
        return (words, kind == .security || kind == .prod)
    }

    /// "Release gate · Builder · 40m ago" on one line: the asker's name gives way first.
    private var facts: some View {
        HStack(spacing: 0) {
            if let stakes {
                Text(stakes.words).foregroundStyle(stakes.urgent ? Ink.ask : Ink.tertiary).layoutPriority(2)
                Text(" · ").foregroundStyle(Ink.tertiary).layoutPriority(2)
            }
            if let from = need.from {
                Text(from).foregroundStyle(Ink.tertiary).layoutPriority(0)
                Text(" · ").foregroundStyle(Ink.tertiary).layoutPriority(2)
            }
            if let at = need.at { Text(ago(at)).foregroundStyle(Ink.tertiary).layoutPriority(2) }
        }
        .font(TextStyle.caption)
        .lineLimit(1)
    }

    private var spokenFacts: String {
        [stakes?.words, need.from, need.at.map { ago($0) }].compactMap { $0 }.joined(separator: " · ")
    }

    private func spoken(_ action: PanelNeeds.Action) -> String {
        if case .approve(proof: true) = action { return "Approve with Touch ID" }
        return action.title
    }

    @ViewBuilder
    private func button(_ action: PanelNeeds.Action) -> some View {
        let busy = model.acting.contains(need.id) ? "Sending your answer" : nil
        switch action {
        case .approve(let proof):
            ActionButton(help: proof ? "Asks for Touch ID, then approves" : "Sends your approval") {
                _ = await model.answer(need.id, "Approve")
            } title: {
                if proof { Label("Approve", systemImage: "touchid") } else { Text("Approve") }
            }
            .buttonStyle(PanelButtonStyle())
            .off(busy)
        case .done:
            ActionButton("Done", help: "Tells the session you did it") {
                await model.act(.decisionDone, ["id": .string(need.id)], done: "Marked done")
            }
            .buttonStyle(PanelButtonStyle())
            .off(busy)
        case .answer(let option):
            ActionButton(action.title, help: "Sends “\(action.title)” to the session") { _ = await model.answer(need.id, option) }
                .buttonStyle(PanelButtonStyle())
                .off(busy)
        case .review(let url):
            Button("Review") { NSWorkspace.shared.open(url) }
                .buttonStyle(PanelButtonStyle())
                .help("Opens the pull request")
        case .open:
            Button("Open", action: open)
                .buttonStyle(PanelButtonStyle())
                .help("Opens it in loom to read and answer")
        }
    }
}

/// Why the last action from the panel failed, where it was pressed, until dismissed.
private struct PanelFailure: View {
    let model: TodayModel
    let text: String

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Ink.bad).accessibilityHidden(true)
            Text(text).foregroundStyle(Ink.label).lineLimit(3).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            Button("Dismiss", systemImage: "xmark") { model.failure = nil }
                .labelStyle(.iconOnly).buttonStyle(.borderless).help("Dismiss")
        }
        .font(TextStyle.callout)
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Failed: \(text)")
    }
}

/// Away: whether loom counts the owner away, and the way to say he is away or back.
private struct AwayLine: View {
    let model: TodayModel

    var body: some View {
        let presence = Presence(model.snapshot?.presence)
        HStack(spacing: 12) {
            Image(systemName: presence.away ? "moon.fill" : "moon").font(Glyph.pane).foregroundStyle(Ink.secondary)
                .frame(width: 22).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text("Away").font(TextStyle.headline).foregroundStyle(Ink.label)
                Text(presence.away ? presence.words() : "You’re here: sessions ask you first").font(TextStyle.callout)
                    .foregroundStyle(Ink.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("Away")
            .accessibilityValue(presence.away ? presence.words() : "Off. You’re here: sessions ask you first.")
            Spacer(minLength: 8)
            if model.snapshot?.owner == true {
                if presence.away {
                    ActionButton("I’m Back", help: "Sessions ask you again") { await model.perform(.back) }
                        .buttonStyle(PanelButtonStyle())
                } else {
                    Menu {
                        Section("Sessions ask the supervisor first") {
                            ForEach(AwaySpan.allCases) { span in
                                Button(span.title) { Task { await model.perform(.away(span)) } }
                            }
                        }
                    } label: {
                        Text("Set Away")
                    }
                    .menuStyle(.button)
                    .controlSize(.small)
                    .fixedSize()
                    .help("While you are away, sessions ask the supervisor first")
                    .accessibilityHint("Opens a menu of how long")
                }
            }
        }
        .padding(.vertical, 4)
    }
}

/// The panel's small buttons: one size, so their edges line up down the rows. The prominent one is Open loom.
struct PanelButtonStyle: ButtonStyle {
    var prominent = false

    func makeBody(configuration: Configuration) -> some View {
        PanelButtonBody(prominent: prominent, label: configuration.label, isPressed: configuration.isPressed)
    }
}

private struct PanelButtonBody<Content: View>: View {
    let prominent: Bool
    let label: Content
    let isPressed: Bool
    @Environment(\.isEnabled) private var isEnabled
    @State private var isHovered = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.control, style: .continuous)
        label
            .font(TextStyle.label)
            .lineLimit(1)
            .foregroundStyle(prominent ? AnyShapeStyle(.white) : AnyShapeStyle(isEnabled ? Ink.label : Ink.tertiary))
            .padding(.horizontal, 10)
            .frame(minWidth: 76, minHeight: 24)
            .background(shape.fill(prominent ? AnyShapeStyle(Ink.accent) : AnyShapeStyle(isHovered || isPressed ? Ink.selected : Ink.fill)))
            .overlay { if prominent && (isHovered || isPressed) { shape.fill(.white.opacity(isPressed ? 0.12 : 0.07)) } }
            .opacity(isEnabled || !prominent ? 1 : 0.4)
            .contentShape(shape)
            .onHover { isHovered = $0 }
            .fixedSize()
    }
}

/// Free space on the disk loom's home is on, against the floor below which loom holds heavy runs back.
nonisolated enum DiskSpace {
    struct Reading: Equatable, Sendable {
        let free: Int64
        /// loom's floor in GB (`guard.min_disk_gb`); nil until loom says it.
        let floor: Double?

        var gigabytes: Double { Double(free) / 1_000_000_000 }
        var isLow: Bool { floor.map { gigabytes < $0 } ?? false }
        /// "4.8 GB free".
        var words: String { "\(gigabytes.formatted(.number.precision(.fractionLength(1)))) GB free" }
        var floorWords: String? {
            floor.map { "Heavy runs wait below \($0.formatted(.number.precision(.fractionLength(0...1)))) GB free" }
        }
    }

    /// The free space, measured off the main thread: macOS may count purgeable space first.
    static func measure() async -> Int64? {
        await Task.detached(priority: .utility) { free() }.value
    }

    /// loom's floor from its settings (`settings.get`'s `guard.min_disk_gb`).
    @MainActor
    static func floor(_ model: TodayModel) async -> Double? {
        guard let client = model.client else { return nil }
        let info: JSON? = try? await client.call(.settingsGet)
        return info?["guard"]["min_disk_gb"].double
    }

    static func free(at url: URL = URL(filePath: NSHomeDirectory())) -> Int64? {
        try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]).volumeAvailableCapacityForImportantUsage
    }
}
