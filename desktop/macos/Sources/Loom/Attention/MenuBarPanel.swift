import AppKit
import SwiftUI

/// loom in the menu bar: its mark with the Needs you count.
struct MenuBarMark: View {
    let model: TodayModel
    let attention: Attention
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        let count = NeedsYouCount.of(model.snapshot)
        HStack(spacing: 3) {
            Image(systemName: count > 0 ? "tray.full.fill" : "tray")
            if count > 0 { Text("\(count)").monospacedDigit() }
        }
        .accessibilityLabel(count == 0 ? "loom: nothing needs you" : "loom: \(plural(count, "thing")) need\(count == 1 ? "s" : "") you")
        .onAppear { attention.openMain = { openWindow(id: "main") } }
    }
}

/// The menu bar's panel: what needs the owner, with each row's answer; full throttle and away; and how the
/// agents and the disk are doing. It reads only what the app's model has read already.
struct MenuBarPanel: View {
    let model: TodayModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var diskFree: Int64?

    static let width: CGFloat = 340

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            needs.padding(14)
            Rectangle().fill(Ink.line).frame(height: 1)
            VStack(spacing: 10) {
                ThrottleLine(model: model)
                AwayLine(model: model)
            }
            .padding(14)
            Rectangle().fill(Ink.line).frame(height: 1)
            footer.padding(14)
        }
        .frame(width: Self.width)
        .background(Ink.window)
        .onAppear { diskFree = DiskSpace.free() }
        .onChange(of: model.refreshCount) { diskFree = DiskSpace.free() }
    }

    @ViewBuilder
    private var needs: some View {
        let board = model.snapshot
        let count = NeedsYouCount.of(board)
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline) {
                Text(headline(board, count)).font(TextStyle.headline).foregroundStyle(count > 0 ? Ink.label : Ink.secondary)
                    .accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                if count > PanelNeeds.limit {
                    Button("All \(count)") { open() }
                        .buttonStyle(.quietLink)
                        .help("Open Needs you in loom")
                }
            }
            if let board, board.owner, board.hidden == nil {
                ForEach(PanelNeeds.top(board), id: \.id) { need in
                    PanelNeedRow(model: model, need: need) { open(need.id) }
                }
                if count == 0 {
                    Text("Agents ask here when they are stuck.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                }
            } else if let error = model.error {
                Text(error).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(3)
            } else if board != nil {
                Text("Your asks show only in the window you open yourself.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
        }
    }

    private func headline(_ board: TodaySnapshot?, _ count: Int) -> String {
        guard board != nil else { return model.error == nil ? "loom is opening…" : "loom can’t read its data" }
        return count == 0 ? "Nothing needs you" : count == 1 ? "1 thing needs you" : "\(count) things need you"
    }

    private var footer: some View {
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                let live = model.liveSessions.filter { $0.endedAt == nil && $0.state != .gone }.count
                Text(live == 0 ? "No agents live" : "\(plural(live, "agent")) live")
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary)
                if let diskFree {
                    let low = diskFree < DiskSpace.low
                    Text(DiskSpace.words(diskFree) + (low ? ", heavy runs may wait" : ""))
                        .font(TextStyle.callout)
                        .foregroundStyle(low ? Ink.ask : Ink.secondary)
                }
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 8)
            Button("Settings", systemImage: "gearshape") {
                openSettings()
                NSApplication.shared.activate()
            }
            .labelStyle(.iconOnly)
            .buttonStyle(.icon)
            .keyboardShortcut(",")
            .help("loom Settings (⌘,)")
            Button("Quit loom", systemImage: "power") { NSApplication.shared.terminate(nil) }
                .labelStyle(.iconOnly)
                .buttonStyle(.icon)
                .keyboardShortcut("q")
                .help("Quit loom (⌘Q)")
            Button("Open loom") { open() }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
                .help("Open loom’s window (↩)")
        }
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
        guard case .ask(let ask) = need.kind, let kind = Alerts.kind(of: ask) else { return AlertKind.allCases.count }
        return kind.rank
    }

    /// A row's one answer in the panel; anything that needs reading first opens loom at it.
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
                if ask.plan != nil || ask.isReadyToMerge { self = .open }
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

/// One ask in the panel: who asked, what, how long ago, and its answer.
private struct PanelNeedRow: View {
    let model: TodayModel
    let need: Need
    let open: () -> Void

    var body: some View {
        let action = PanelNeeds.Action(need)
        HStack(alignment: .center, spacing: 10) {
            Button(action: open) {
                HStack(alignment: .top, spacing: 10) {
                    Avatar(name: need.from ?? "loom", size: 22).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(need.short).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                        Text(facts).font(TextStyle.caption).foregroundStyle(stakes == nil ? Ink.tertiary : Ink.ask).lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.row())
            .accessibilityLabel("\(facts): \(need.short)")
            .accessibilityHint("Opens it in loom")
            button(action)
                .accessibilityLabel("\(spoken(action)): \(need.short)")
        }
        .padding(.leading, -6)
    }

    private func spoken(_ action: PanelNeeds.Action) -> String {
        if case .approve(proof: true) = action { return "Approve with Touch ID" }
        return action.title
    }

    /// Security, prod or a gate, in words: it colours the line, and VoiceOver reads it.
    private var stakes: String? {
        guard case .ask(let ask) = need.kind, let kind = Alerts.kind(of: ask), kind != .agent else { return nil }
        return ask.gate != nil ? ask.kind : kind.label
    }

    private var facts: String {
        let who = need.from.map { "\($0)" }
        let when = need.at.map { ago($0) }
        return [stakes, who, when].compactMap { $0 }.joined(separator: " · ")
    }

    @ViewBuilder
    private func button(_ action: PanelNeeds.Action) -> some View {
        let busy = model.acting.contains(need.id)
        switch action {
        case .approve(let proof):
            ActionButton(help: proof ? "Asks for Touch ID, then approves" : "Sends your approval") {
                _ = await model.answer(need.id, "Approve")
            } title: {
                if proof { Label("Approve", systemImage: "touchid") } else { Text("Approve") }
            }
            .buttonStyle(.secondary)
            .off(busy ? "Sending your answer" : nil)
        case .done:
            ActionButton("Done", help: "Tells the session you did it") {
                await model.act(.decisionDone, ["id": .string(need.id)], done: "Marked done")
            }
            .buttonStyle(.secondary)
            .off(busy ? "Sending your answer" : nil)
        case .answer(let option):
            ActionButton(action.title, help: "Sends this answer to the session") { _ = await model.answer(need.id, option) }
                .buttonStyle(.secondary)
                .lineLimit(1)
                .off(busy ? "Sending your answer" : nil)
        case .review(let url):
            Button("Review") { NSWorkspace.shared.open(url) }
                .buttonStyle(.secondary)
                .help("Opens the pull request")
        case .open:
            Button("Open", action: open)
                .buttonStyle(.secondary)
                .help("Opens it in loom to read and answer")
        }
    }
}

/// Full throttle: its state in words, and its switch once loom's core offers the operations to turn it.
private struct ThrottleLine: View {
    let model: TodayModel
    @State private var span = "12h"

    /// The switch shows once loom's core offers these operations; until then the line says the state only.
    static let turnOn = LoomOp(rawValue: "throttle.on")
    static let turnOff = LoomOp(rawValue: "throttle.off")
    private static let spans = [("4h", "4 h"), ("12h", "12 h"), ("24h", "24 h"), ("7d", "Until off")]

    var body: some View {
        let throttle = model.snapshot?.throttle.flatMap { $0.isNull ? nil : $0 }
        let isOn = throttle != nil
        let state = isOn ? throttle?["until"].date.map { "On until \(Clock.when($0))" } ?? "On" : "Off: agents ask first"
        PanelLine(symbol: isOn ? "bolt.fill" : "bolt", tint: isOn ? Ink.ask : Ink.secondary, title: "Full throttle", state: state) {
            if let on = Self.turnOn, let off = Self.turnOff {
                HStack(spacing: 6) {
                    if !isOn {
                        Picker("For", selection: $span) {
                            ForEach(Self.spans, id: \.0) { Text($0.1).tag($0.0) }
                        }
                        .labelsHidden()
                        .controlSize(.small)
                        .fixedSize()
                        .help("How long full throttle stays on; “Until off” ends after 7 days at most")
                        .accessibilityLabel("Full throttle for")
                    }
                    Toggle("Full throttle", isOn: Binding(get: { isOn }, set: { turn in
                        Task {
                            if turn {
                                await model.act(on, ["for": .string(span)], done: "Full throttle is on")
                            } else {
                                await model.act(off, [:], done: "Full throttle is off: agents ask you again")
                            }
                        }
                    }))
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .labelsHidden()
                    .help(isOn ? "Turn it off: agents ask you again" : "Asks for Touch ID, then agents merge their own ready PRs")
                    .off(model.acting.contains(on.rawValue) || model.acting.contains(off.rawValue) ? "Saving your change" : nil)
                }
            }
        }
    }
}

/// Away: whether loom counts the owner away, and the way to say he is away or back.
private struct AwayLine: View {
    let model: TodayModel

    var body: some View {
        let presence = Presence(model.snapshot?.presence)
        PanelLine(symbol: presence.away ? "moon.fill" : "moon", tint: Ink.secondary, title: "Away",
                  state: presence.away ? presence.words() : "Here: sessions ask you first") {
            if model.snapshot?.owner == true {
                if presence.away {
                    ActionButton("I’m Back", help: "Sessions ask you again") { await model.perform(.back) }
                        .buttonStyle(.secondary)
                } else {
                    Menu {
                        ForEach(AwaySpan.allCases) { span in
                            Button(span.title) { Task { await model.perform(.away(span)) } }
                        }
                    } label: {
                        Text("Go Away")
                    }
                    .menuStyle(.button)
                    .buttonStyle(.secondary)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .help("While you are away, sessions ask the supervisor first")
                }
            }
        }
    }
}

/// A switch's line: a mark, its name over its state in words, and its control on the right.
private struct PanelLine<Control: View>: View {
    let symbol: String
    let tint: Color
    let title: String
    let state: String
    @ViewBuilder var control: () -> Control

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: symbol).font(Glyph.pane).foregroundStyle(tint).frame(width: 22).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                Text(state).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(title)
            .accessibilityValue(state)
            Spacer(minLength: 8)
            control()
        }
    }
}

/// Free space on the disk loom's home is on, as macOS counts it for what the owner keeps.
nonisolated enum DiskSpace {
    /// Under this, heavy runs start to wait for room.
    static let low: Int64 = 5_000_000_000

    static func free(at url: URL = URL(filePath: NSHomeDirectory())) -> Int64? {
        try? url.resourceValues(forKeys: [.volumeAvailableCapacityForImportantUsageKey]).volumeAvailableCapacityForImportantUsage
    }

    static func words(_ bytes: Int64) -> String {
        "\(ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)) free"
    }
}
