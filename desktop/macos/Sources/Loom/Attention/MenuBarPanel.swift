import AppKit
import SwiftUI

/// loom in the menu bar: its mark with the Needs you count, as the Dock badge says it.
struct MenuBarMark: View {
    let model: TodayModel
    let attention: Attention
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        HStack(spacing: 3) {
            Image(nsImage: LoomGlyph.image)
            if let count = NeedsYouCount.badge(model.snapshot) { Text(count).monospacedDigit() }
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
/// and the disk are doing. It reads what the app's model has read, plus loom's disk floor and the free space each
/// time it opens.
struct MenuBarPanel: View {
    let model: TodayModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    /// Free disk in bytes, measured off the main thread while the panel is open.
    @State private var free: Int64?
    /// loom's disk floor in GB, read each time the panel opens.
    @State private var floor: Double?
    /// The panel's window, and whether it is open: AppKit says, as its window takes and gives up the keyboard.
    @State private var host: ObjectIdentifier?
    @State private var isOpen = false
    @Environment(\.colorSchemeContrast) private var contrast

    init(model: TodayModel, free: Int64? = nil, floor: Double? = nil) {
        self.model = model
        _free = State(initialValue: free)
        _floor = State(initialValue: floor)
    }

    static let width: CGFloat = 360
    /// The left edge every row's avatar or glyph starts at.
    static let edge: CGFloat = 12
    /// The avatar or glyph column, and the space after it: every line's words start at `edge + lead`.
    static let column: CGFloat = 22
    static let gap: CGFloat = 8
    static var lead: CGFloat { column + gap }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            needs.padding(.vertical, 12)
            divider
            VStack(spacing: 0) {
                PanelThrottleLine(model: model)
                AwayLine(model: model)
            }
            .padding(.vertical, 4)
            if let failure = model.failure, failure.on == nil {
                PanelFailure(model: model, text: failure.text).padding(.horizontal, Self.edge).padding(.bottom, 10)
            }
            divider
            footer.padding(.horizontal, Self.edge).padding(.vertical, 10)
        }
        .frame(width: Self.width)
        .background(Ink.window)
        .background(HostWindow { window in
            host = ObjectIdentifier(window)
            if window.isKeyWindow { opened() }
        })
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didBecomeKeyNotification)) { note in
            if isHost(note) { opened() }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSWindow.didResignKeyNotification)) { note in
            if isHost(note) { isOpen = false }
        }
        .task(id: model.refreshCount) {
            guard isOpen else { return }
            free = await DiskSpace.measure() ?? free
        }
    }

    private func isHost(_ note: Notification) -> Bool {
        (note.object as? NSWindow).map { ObjectIdentifier($0) == host } ?? false
    }

    /// Each time the panel opens: a fresh read, the free space, and loom's floor, which Settings may have changed.
    private func opened() {
        guard !isOpen else { return }
        isOpen = true
        model.readAgain()
        Task {
            async let space = DiskSpace.measure()
            floor = await DiskSpace.floor(model) ?? floor
            free = await space ?? free
        }
    }

    private func openPane(_ section: SettingsSection) {
        UserDefaults.standard.set(section.rawValue, for: .settingsPane)
        openSettings()
        NSApplication.shared.activate()
    }

    // Increase Contrast draws the dividers in a quiet text ink, which reads at 3:1 or more.
    private var divider: some View { Rectangle().fill(contrast == .increased ? Ink.tertiary : Ink.line).frame(height: 1) }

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
                // Sessions' questions and reviews are not loom's count: one quiet line, never rows under its header.
                if board.fromSessions > 0 {
                    Button { open() } label: {
                        Text(Need.Section.room.heading(board.fromSessions)).font(TextStyle.callout)
                    }
                    .buttonStyle(.quietLink)
                    .help("Questions and reviews from sessions: opens Today")
                    .padding(.leading, Self.edge + Self.lead)
                } else if count == 0 {
                    Text("Agents ask here when they are stuck.").font(TextStyle.callout).foregroundStyle(Ink.secondary)
                        .padding(.leading, Self.edge + Self.lead)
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
        HStack(alignment: .center, spacing: Self.gap) {
            if board != nil, count == 0 {
                Image(systemName: "checkmark.circle.fill").font(Glyph.pane).foregroundStyle(Ink.ok).frame(width: Self.column)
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
                Button("Full Throttle Options…") { openPane(.autonomy) }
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
            .help("Settings, full throttle options and Quit")
            .accessibilityLabel("More: Settings, full throttle options and Quit")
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

/// The asks the panel shows: security, prod and gates first, then the oldest. Only loom's own Needs you rows, the
/// ones its count counts, so the header and the rows under it never disagree.
enum PanelNeeds {
    static let limit = 3

    static func top(_ board: TodaySnapshot, limit: Int = limit) -> [Need] {
        let counted = Need.all(board).filter { $0.section(in: board) != .room }
        let ranked = counted.enumerated().map { index, need in (rank(need), index, need) }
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
            // A merge is never one click from the menu bar: loom shows it first.
            case .row: self = .open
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

    @Environment(\.colorSchemeContrast) private var contrast

    /// The row's hover fill reaches this far past the panel's edge column.
    static let inset: CGFloat = 6

    /// The facts' ink: tertiary, or secondary under Increase Contrast.
    private var quiet: Color { contrast == .increased ? Ink.secondary : Ink.tertiary }

    var body: some View {
        let action = PanelNeeds.Action(need)
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .center, spacing: 8) {
                Button(action: open) {
                    HStack(alignment: .top, spacing: MenuBarPanel.gap) {
                        Avatar(name: need.from ?? "loom", size: MenuBarPanel.column).accessibilityHidden(true)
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
                Text(stakes.words).foregroundStyle(stakes.urgent ? Ink.ask : quiet).layoutPriority(2)
                Text(" · ").foregroundStyle(quiet).layoutPriority(2)
            }
            if let from = need.from {
                Text(from).foregroundStyle(quiet).layoutPriority(0)
                Text(" · ").foregroundStyle(quiet).layoutPriority(2)
            }
            if let at = need.at { Text(ago(at)).foregroundStyle(quiet).layoutPriority(2) }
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
            ActionButton(help: proof ? "Asks for Touch ID, then approves" : "Sends your approval, with Undo in loom") {
                model.answerFromOutside(need.id, "Approve")
                open()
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
            ActionButton(action.title, help: "Sends “\(action.title)” to the session, with Undo in loom") {
                model.answerFromOutside(need.id, option)
                open()
            }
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

/// Full throttle in the panel: #57's state, words and acts in the panel's size. Its title and time left fit two lines;
/// what it lets agents do is its tooltip and VoiceOver's, and a warning, when there is one, sits under it.
private struct PanelThrottleLine: View {
    let model: TodayModel

    var body: some View {
        TimelineView(.everyMinute) { context in
            let state = ThrottleState(model.snapshot?.throttle)
            VStack(alignment: .leading, spacing: 4) {
                PanelLine(symbol: state.isOn ? "bolt.fill" : "bolt", tint: state.isOn ? Ink.ask : Ink.secondary,
                          title: state.title(now: context.date), titleInk: state.isOn ? Ink.ask : Ink.label,
                          detail: state.isOn ? (state.left(now: context.date) ?? "On") : "Off: merges wait for you") {
                    control(state)
                }
                .help(ThrottleState.promise)
                .accessibilityValue(state.spoken(now: context.date))
                if let notice = state.notice {
                    Label(notice, systemImage: "exclamationmark.triangle")
                        .font(TextStyle.callout)
                        .foregroundStyle(Ink.ask)
                        .lineLimit(2)
                        .help(notice)
                        .padding(.leading, MenuBarPanel.lead)
                }
            }
            .padding(.horizontal, MenuBarPanel.edge)
            .padding(.vertical, 8)
            .background(state.isOn ? Ink.askFill : .clear)
        }
    }

    @ViewBuilder
    private func control(_ state: ThrottleState) -> some View {
        if state.isOn {
            ActionButton("Turn Off", help: "Agents ask you again before merging") { await model.perform(.fullThrottleOff) }
                .buttonStyle(PanelButtonStyle())
                .accessibilityLabel("Turn off full throttle")
        } else {
            PanelMenuButton(title: "Turn On", symbol: "bolt", section: "Asks for Touch ID",
                            items: ThrottleSpan.allCases.map { span in (span.title, { turnOn(span) }) })
                .disabled(state.reach.coversNothing)
                .help(FullThrottleSwitch.turnOnHelp(state.reach))
                .accessibilityLabel("Turn on full throttle")
                .accessibilityHint("Opens a menu of how long it lasts")
        }
    }

    private func turnOn(_ span: ThrottleSpan) {
        Task { @MainActor in await model.perform(.fullThrottle(span)) }
    }
}

/// Away: whether loom counts the owner away, and the way to say he is away or back.
private struct AwayLine: View {
    let model: TodayModel

    var body: some View {
        let presence = Presence(model.snapshot?.presence)
        PanelLine(symbol: presence.away ? "moon.fill" : "moon", tint: Ink.secondary, title: "Away", titleInk: Ink.label,
                  detail: presence.away ? presence.words() : "Off: sessions ask you first") {
            if model.snapshot?.owner == true {
                if presence.away {
                    ActionButton("I’m Back", help: "Sessions ask you again") { await model.perform(.back) }
                        .buttonStyle(PanelButtonStyle())
                } else {
                    PanelMenuButton(title: "Set Away", symbol: nil, section: "Sessions ask the supervisor first",
                                    items: AwaySpan.allCases.map { span in (span.title, { away(span) }) })
                        .help("While you are away, sessions ask the supervisor first")
                        .accessibilityHint("Opens a menu of how long")
                }
            }
        }
        .accessibilityValue(presence.away ? presence.words() : "Off. Sessions ask you first.")
        .padding(.horizontal, MenuBarPanel.edge)
        .padding(.vertical, 8)
    }

    private func away(_ span: AwaySpan) {
        Task { @MainActor in await model.perform(.away(span)) }
    }
}

/// A panel line: a glyph in the avatar column, a title and one line under it, and its controls.
private struct PanelLine<Controls: View>: View {
    let symbol: String
    let tint: Color
    let title: String
    let titleInk: Color
    let detail: String
    @ViewBuilder let controls: () -> Controls

    var body: some View {
        HStack(alignment: .center, spacing: MenuBarPanel.gap) {
            Image(systemName: symbol).font(Glyph.pane).foregroundStyle(tint)
                .frame(width: MenuBarPanel.column).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(TextStyle.headline).foregroundStyle(titleInk).lineLimit(1)
                Text(detail).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(title)
            controls()
        }
    }
}

/// A panel button that opens a menu of choices, drawn as the panel's other buttons are, with a chevron.
private struct PanelMenuButton: View {
    let title: String
    let symbol: String?
    let section: String
    let items: [(String, () -> Void)]
    @State private var anchor = MenuAnchor()

    var body: some View {
        Button {
            anchor.pop(section: section, items: items)
        } label: {
            HStack(spacing: 4) {
                if let symbol { Image(systemName: symbol).accessibilityHidden(true) }
                Text(title)
                Image(systemName: "chevron.down").font(Glyph.fold).accessibilityHidden(true)
            }
        }
        .buttonStyle(PanelButtonStyle())
        .background(MenuAnchorView(anchor: anchor))
    }
}

/// Where a panel menu opens: under its button.
@MainActor private final class MenuAnchor {
    weak var view: NSView?
    private var actions: [() -> Void] = []

    func pop(section: String, items: [(String, () -> Void)]) {
        guard let view else { return }
        actions = items.map(\.1)
        let menu = NSMenu()
        menu.addItem(.sectionHeader(title: section))
        for (index, item) in items.enumerated() {
            let entry = NSMenuItem(title: item.0, action: #selector(MenuTarget.run(_:)), keyEquivalent: "")
            entry.tag = index
            entry.target = target
            menu.addItem(entry)
        }
        target.run = { [weak self] index in self?.actions[index]() }
        menu.popUp(positioning: nil, at: NSPoint(x: 0, y: view.isFlipped ? view.bounds.height + 4 : -4), in: view)
    }

    private let target = MenuTarget()
}

@MainActor private final class MenuTarget: NSObject {
    var run: (Int) -> Void = { _ in }

    @objc func run(_ item: NSMenuItem) { run(item.tag) }
}

private struct MenuAnchorView: NSViewRepresentable {
    let anchor: MenuAnchor

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        anchor.view = view
        return view
    }

    func updateNSView(_ view: NSView, context: Context) { anchor.view = view }
}

/// Hands over the window a view is shown in, once it is in one.
private struct HostWindow: NSViewRepresentable {
    let found: (NSWindow) -> Void

    func makeNSView(context: Context) -> Probe { Probe(found: found) }
    func updateNSView(_ view: Probe, context: Context) {}

    final class Probe: NSView {
        let found: (NSWindow) -> Void

        init(found: @escaping (NSWindow) -> Void) {
            self.found = found
            super.init(frame: .zero)
        }

        required init?(coder: NSCoder) { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let window { found(window) }
        }
    }
}

/// The panel's buttons: one size, so their edges line up down the rows. The prominent one is Open loom.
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
    @Environment(\.colorSchemeContrast) private var contrast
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
            // Increase Contrast outlines each button, as macOS's own do.
            .overlay { if contrast == .increased && !prominent { shape.strokeBorder(Ink.label.opacity(0.55), lineWidth: 1) } }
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
