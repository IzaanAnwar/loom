import SwiftUI

/// The small form an item lever opens, for one item or the items picked on Work.
enum ItemSheet: Identifiable, Equatable {
    case give(BoardItem)
    case cancel([String])
    case block([String])
    case snooze([String])
    case qa(BoardItem)
    case why(BoardItem)
    /// A command to paste, when loom couldn't open a terminal tab for it.
    case command(CommandOffer)

    var id: String {
        switch self {
        case .give(let item): "give.\(item.id)"
        case .cancel(let ids): "cancel.\(ids.joined(separator: ","))"
        case .block(let ids): "block.\(ids.joined(separator: ","))"
        case .snooze(let ids): "snooze.\(ids.joined(separator: ","))"
        case .qa(let item): "qa.\(item.id)"
        case .why(let item): "why.\(item.id)"
        case .command(let offer): "command.\(offer.command)"
        }
    }

    static func == (a: ItemSheet, b: ItemSheet) -> Bool { a.id == b.id }
}

extension BoardItem {
    /// Still open: not done, cancelled or archived. Only an open item takes the lifecycle levers.
    var isOpen: Bool { !isDone && ended == nil && !isArchived }
}

/// The item levers as menu entries: the card's menu, the panel's ••• menu and the panel's own row read the same list.
struct ItemLeverMenu: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        if item.kind == .agent, item.isOpen {
            Button("Give to…") { model.shell.itemSheet = .give(item) }
                .disabled(model.liveSessions.allSatisfy { $0.endedAt != nil })
            Button("Start a Builder") { Task { await model.startBuilder(item) } }
            Menu("Snooze Until") {
                ForEach(SnoozeDay.choices(from: .now, calendar: .current), id: \.title) { choice in
                    Button(choice.title) { Task { await model.performBulk(.snooze([item.id], until: choice.day)) } }
                }
                Divider()
                Button("Pick a Day…") { model.shell.itemSheet = .snooze([item.id]) }
            }
            if item.isBlocked {
                Button("Unblock") { Task { await model.perform(.unblock(item.id)) } }
            } else {
                Button("Block…") { model.shell.itemSheet = .block([item.id]) }
            }
            Button("Record QA Check…") { model.shell.itemSheet = .qa(item) }
            Button("Cancel Item…", role: .destructive) { model.shell.itemSheet = .cancel([item.id]) }
        }
        if item.kind == .agent {
            Button("Why This Stage?") { model.shell.itemSheet = .why(item) }
        }
    }
}

/// The panel's levers for an agent item: hand it on, start a builder, mark it done, and the rest in a menu.
struct ItemLevers: View {
    let model: TodayModel
    let item: BoardItem
    /// What `work.done.check` said; read when the item or loom changes.
    @State private var check: JSON?

    /// Done is offered only when loom has the evidence for it.
    private var ready: Bool { check?["ready"].bool == true }
    private var missing: String? {
        guard let check, !ready else { return nil }
        return check["missing"].string ?? "loom has no evidence it is done"
    }

    var body: some View {
        if item.kind == .agent, item.isOpen {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Button("Give to…") { model.shell.itemSheet = .give(item) }
                        .off(model.liveSessions.allSatisfy { $0.endedAt != nil } ? "No agent is running to give it to" : nil)
                        .help("Hand it to a running agent with a note")
                    ActionButton("Start a Builder", help: "Open a terminal tab in its repo with a builder on it") {
                        await model.startBuilder(item)
                    }
                    if ready {
                        ActionButton("Accept as Done", help: "loom has the evidence it works: close it as Done") {
                            if await model.perform(.markDone(item.id, short: item.short)) { await readCheck() }
                        }
                    }
                    Menu("More") { ItemLeverMenu(model: model, item: item) }
                        .menuStyle(.button)
                        .menuIndicator(.visible)
                        .fixedSize()
                        .accessibilityLabel("More levers for \(item.short)")
                }
                .buttonStyle(.secondary)
                .controlSize(.small)
                if let missing {
                    Text("Not done yet: \(missing)").font(TextStyle.detail).foregroundStyle(Ink.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .task(id: "\(item.id)|\(item.stage)|\(model.refreshCount)") { await readCheck() }
        }
    }

    private func readCheck() async {
        guard let client = model.client else { return }
        check = try? await client.call(.workDoneCheck, args: ["id": item.id])
    }
}

/// Every item lever's form, shown over the window.
struct ItemSheetView: View {
    let model: TodayModel
    let sheet: ItemSheet

    var body: some View {
        switch sheet {
        case .give(let item): GiveSheet(model: model, item: item)
        case .cancel(let ids):
            ReasonSheet(model: model, ids: ids, verb: "Cancel", keep: "Keep", prompt: "Why it is no longer wanted") { .cancel(ids, why: $0) }
        case .block(let ids):
            ReasonSheet(model: model, ids: ids, verb: "Block", keep: "Cancel", prompt: "What it waits on") { .block(ids, why: $0) }
        case .snooze(let ids): SnoozeSheet(model: model, ids: ids)
        case .qa(let item): QASheet(model: model, item: item)
        case .why(let item): WhySheet(model: model, item: item)
        case .command(let offer): CommandSheet(model: model, offer: offer)
        }
    }
}

/// The frame every lever form shares: a title, the form, and Cancel and the act at the bottom.
private struct LeverForm<Fields: View>: View {
    let title: String
    let act: String
    /// The button that closes the form with nothing done.
    var keep = "Cancel"
    var role: ButtonRole?
    /// Why the act can't run yet, in words; nil when it can.
    var notYet: String?
    let run: () async -> Bool
    @ViewBuilder let fields: () -> Fields
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(title).font(TextStyle.heading).foregroundStyle(Ink.label).padding([.horizontal, .top], 20)
                .accessibilityAddTraits(.isHeader)
            Form { fields() }
                .formStyle(.grouped)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Spacer()
                Button(keep, role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                ActionButton(act, role: role, help: notYet) {
                    if await run() { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(notYet != nil)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: Metrics.sheet)
    }
}

/// Hands an item to a running agent through the room, with a note on what to do first.
private struct GiveSheet: View {
    let model: TodayModel
    let item: BoardItem
    @State private var to = ""
    @State private var note = ""

    private var live: [AgentBoard.LiveSession] { model.liveSessions.filter { $0.endedAt == nil } }

    var body: some View {
        LeverForm(title: "Give “\(item.short)” to…", act: "Give", notYet: to.isEmpty ? "Pick an agent first" : nil) {
            let name = live.first { $0.id == to }?.name ?? to
            return await model.perform(.give(item.id, short: item.short, to: to, name: name, note: note))
        } fields: {
            Picker("Agent", selection: $to) {
                Text("Pick one").tag("")
                ForEach(live) { session in
                    Text(session.isResting ? "\(session.name) (resting)" : session.name).tag(session.id)
                }
            }
            TextField("Note", text: $note, prompt: Text("What to do first; empty asks it to take the item from here"), axis: .vertical)
                .lineLimit(2...6)
            Text("It gets the item as a handoff in the room, takes the item’s claims and owns it from there.")
                .font(TextStyle.detail).foregroundStyle(Ink.secondary)
        }
        .onAppear { to = live.count == 1 ? live[0].id : to }
    }
}

/// Cancel or Block with the reason loom keeps on each item.
private struct ReasonSheet: View {
    let model: TodayModel
    let ids: [String]
    let verb: String
    /// The button that keeps things as they are.
    let keep: String
    let prompt: String
    let act: (String) -> OwnerAct
    @State private var reason = ""
    @FocusState private var focused: Bool

    private var what: String {
        ids.count == 1 ? (model.agentItems.first { $0.id == ids[0] }.map { "“\($0.short)”" } ?? ids[0]) : plural(ids.count, "item")
    }
    /// The buttons name what they do to the item: Keep Item and Cancel Item, not Cancel and Cancel.
    private var noun: String { ids.count == 1 ? "Item" : "Items" }

    var body: some View {
        LeverForm(title: "\(verb) \(what)", act: "\(verb) \(noun)", keep: keep == "Keep" ? "Keep \(noun)" : keep,
                  role: verb == "Cancel" ? .destructive : nil,
                  notYet: reason.trimmed.isEmpty ? "Say why first" : nil) {
            if ids.count == 1 { return await model.performBulk(act(reason)) }
            let done = await model.performBulk(act(reason))
            if done { model.shell.picks.clear() }
            return done
        } fields: {
            TextField("Why", text: $reason, prompt: Text(prompt), axis: .vertical).lineLimit(2...5).focused($focused)
        }
        .onAppear { focused = true }
    }
}

/// Snooze until a day picked on a calendar.
private struct SnoozeSheet: View {
    let model: TodayModel
    let ids: [String]
    @State private var day = Calendar.current.date(byAdding: .day, value: 7, to: .now) ?? .now
    /// A snooze lasts until a later day: tomorrow at the soonest.
    private var tomorrow: Date {
        Calendar.current.date(byAdding: .day, value: 1, to: Calendar.current.startOfDay(for: .now)) ?? .now
    }

    var body: some View {
        LeverForm(title: "Snooze \(ids.count == 1 ? "until" : "\(plural(ids.count, "item")) until")", act: "Snooze") {
            let done = await model.performBulk(.snooze(ids, until: day))
            if done, ids.count > 1 { model.shell.picks.clear() }
            return done
        } fields: {
            DatePicker("Until", selection: $day, in: tomorrow..., displayedComponents: .date)
                .datePickerStyle(.graphical)
            Text("It leaves Today and the Stale list until that morning.")
                .font(TextStyle.detail).foregroundStyle(Ink.secondary)
        }
    }
}

/// The owner's own QA check: where, what, what he saw, and whether it passed.
private struct QASheet: View {
    let model: TodayModel
    let item: BoardItem
    @State private var check = QACheck()

    var body: some View {
        LeverForm(title: "QA check of “\(item.short)”", act: "Record", notYet: check.missing) {
            guard let act = OwnerAct.qaCheck(item.id, check) else { return false }
            return await model.perform(act)
        } fields: {
            Section {
                Picker("Result", selection: $check.passed) {
                    Text("Passed").tag(Bool?.some(true))
                    Text("Failed").tag(Bool?.some(false))
                }
                .pickerStyle(.segmented)
                Text(check.passed == false ? "Failed records what broke; the item stays open." : "Passed marks the item Done.")
                    .font(TextStyle.detail).foregroundStyle(Ink.secondary)
                TextField("Where", text: $check.environment, prompt: Text("QA, staging, this Mac"))
                TextField("Checked", text: $check.checks, prompt: Text("What you tried"), axis: .vertical).lineLimit(2...4)
                TextField("Saw", text: $check.result, prompt: Text("What happened"), axis: .vertical).lineLimit(2...4)
            }
            Section {
                TextField("Commit", text: $check.revision, prompt: Text("Its newest merge when empty"))
                TextField("Links", text: $check.links, prompt: Text("A screenshot or a run, optional"))
                TextField("Notes", text: $check.notes, prompt: Text("Optional"), axis: .vertical).lineLimit(1...4)
            }
        }
    }
}

/// Why an item is at its stage: the fact that put it there and the facts behind it, from `work.why`.
private struct WhySheet: View {
    let model: TodayModel
    let item: BoardItem
    @State private var data: PageData
    @Environment(\.dismiss) private var dismiss

    init(model: TodayModel, item: BoardItem) {
        self.model = model
        self.item = item
        _data = State(initialValue: PageData(PageRead.why(item.id).operation, args: PageRead.why(item.id).args))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Why “\(item.short)” is \(item.stage.words)").font(TextStyle.heading).foregroundStyle(Ink.label)
                .accessibilityAddTraits(.isHeader)
            PageBody(data: data, title: "why") { why in
                ScrollView {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(why["cause"].string ?? "loom has no single fact that moved it here.")
                            .font(TextStyle.body).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                        ForEach(why["warnings"].array.compactMap(\.string), id: \.self) { warning in
                            Label(warning, systemImage: "exclamationmark.triangle").font(TextStyle.callout).foregroundStyle(Ink.ask)
                        }
                        if !why["facts"].array.isEmpty { SectionLabel("Facts", count: why["facts"].array.count, top: 4) }
                        ForEach(Array(why["facts"].array.enumerated()), id: \.offset) { _, fact in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(fact["what"].text).font(TextStyle.body).foregroundStyle(Ink.label)
                                HStack(spacing: 6) {
                                    Text(fact["kind"].text.sentence)
                                    if let note = fact["note"].string { Text("· \(note)") }
                                    Ago(value: fact["at"])
                                }
                                .font(TextStyle.detail).foregroundStyle(Ink.secondary)
                            }
                            .accessibilityElement(children: .combine)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
            .frame(minHeight: 160, maxHeight: 420)
            HStack {
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: Metrics.sheet)
        .keepsFresh(data, model, every: 30, key: item.id)
    }
}
