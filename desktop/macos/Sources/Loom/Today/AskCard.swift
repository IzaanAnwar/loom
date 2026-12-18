// The one ask card. Everything the owner needs to answer is on it: what it is, who asked and when, the full ask, why
// it matters, the facts the asker gathered, the options with what each does, and the answer itself. Approving a gate
// asks for Touch ID in loom's core, with loom's own words.
import AppKit
import SwiftUI

/// One open ask as `today.get`'s `cards` carry it (the core's ask card).
struct Ask: Identifiable {
    let card: JSON

    var id: String { card["id"].text }
    var gate: String? { card["gate_for"].string }
    var headline: String { card["headline"].string ?? card["what"].text }
    /// A long ask's opening: up to its first heading, or its first 600 characters at a paragraph's end.
    var lead: String {
        let text = ask
        guard text.count > 600 else { return text }
        if let heading = text.range(of: "\n#") { return String(text[..<heading.lowerBound]).trimmed }
        let cut = text.prefix(600)
        return String(cut.range(of: "\n\n", options: .backwards).map { cut[..<$0.lowerBound] } ?? cut).trimmed + "…"
    }

    /// The ask as a list names it.
    var short: String { card["short"].string?.nilIfEmpty ?? headline }
    var ask: String { card["ask_plain"].string ?? card["ask"].text }
    var situation: String? { card["situation"].string?.nilIfEmpty }
    var why: String? { card["why_given"].bool ? card["why"].string?.nilIfEmpty : nil }
    var workID: String? { card["work"]["id"].string ?? card["work_id"].string }
    var asker: String? { card["session_name"].string ?? card["asker"].string?.nilIfEmpty }
    var openedAt: Date? { card["opened_at"].date }
    var options: [String] { card["options"].array.compactMap(\.string) }
    var descriptions: [String] { card["descriptions"].array.compactMap(\.string) }
    var plan: AskPlan? { card["plan"].isNull ? nil : AskPlan(card: card["plan"]) }
    var prURL: URL? { card["gate"]["pr_url"].string.flatMap(URL.init(string:)) }

    /// What kind of ask it is, as its label says it.
    var kind: String {
        if let gate { return "\(gate.sentence) gate" }
        switch card["kind"].string {
        case "approval": return "Approval"
        case "review": return "Review"
        case "command": return "Command to run"
        case "task": return "Task for you"
        default: return "Decision"
        }
    }

    var symbol: String {
        if gate != nil { return "lock.shield" }
        switch card["kind"].string {
        case "review": return "eye"
        case "command": return "terminal"
        default: return "questionmark.bubble"
        }
    }

    /// A command or a task with nothing to choose ends by being done; there is nothing to approve or reject.
    var isChore: Bool { gate == nil && options.count <= 1 && ["command", "task"].contains(card["kind"].string) }

    /// A gate's approve button names what it lets through.
    var approveTitle: String {
        switch gate {
        case "merge": "Approve Merge"
        case "release": "Approve Release"
        case "prod": "Approve Prod Deploy"
        default: "Approve"
        }
    }

}

/// A proposed plan: the items that approving it creates.
struct AskPlan {
    let card: JSON

    struct Item {
        let key: String, title: String, facts: String
    }

    var parent: String { card["parent"].text }
    var forecast: String { card["forecast"].text }
    var notes: [String] { card["notes"].array.compactMap(\.string) }
    var relayedBy: String? { card["relayed_by"].string }

    var items: [Item] {
        card["items"].array.map { item in
            let after = item["after"].array.compactMap(\.string)
            let facts = [item["type"].string, item["repo"].string, item["owner"].string,
                         after.isEmpty ? nil : "after " + after.joined(separator: ", ")]
            return Item(key: item["key"].text, title: item["title"].text, facts: facts.compactMap { $0 }.joined(separator: " · "))
        }
    }
}

struct AskCard: View {
    let ask: Ask
    let model: TodayModel
    /// The first card on the page takes ⌘↩, so the shortcut never answers one out of sight.
    var isFirst = false
    /// Open in a list whose line already names it and says who asked: the card shows only what follows.
    var inList = false
    @State private var picked: Int?
    @State private var showsAll = false
    @State private var replying = false
    @State private var reply = ""
    @State private var rejecting = false
    @State private var reason = ""
    @FocusState private var replyFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !inList { header }
            if !inList || ask.headline != ask.short {
                Text(ask.headline)
                    .font(inList ? TextStyle.body : TextStyle.title)
                    .foregroundStyle(inList ? Ink.secondary : Ink.label)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let plan = ask.plan {
                PlanLine(model: model, ask: ask, plan: plan)
            } else {
                if ask.card["kind"].string == "command" {
                    if let situation = ask.situation { ClampedText(situation).foregroundStyle(Ink.secondary) }
                    CommandBlock(command: ask.ask.hasPrefix("! ") ? String(ask.ask.dropFirst(2)) : ask.ask)
                } else if ask.situation != nil || ask.ask != ask.headline {
                    ClampedText([ask.situation, ask.ask != ask.headline ? ask.ask : nil].compactMap { $0 }.joined(separator: "\n\n"))
                        .foregroundStyle(Ink.secondary)
                }
                if let why = ask.why {
                    Text("Why now: \(why)").font(TextStyle.body).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
                }
            }
            AskFacts(card: ask.card)
            if ask.gate == nil && ask.plan == nil && ask.options.count > 1 { options }
            if replying { replyField.transition(.opacity) }
            actions.off(model.acting.contains(ask.id) ? "Sending your answer" : nil).padding(.top, 2)
            InPlaceFailure(model: model, id: ask.id)
        }
        .font(TextStyle.body)
        .textSelection(.enabled)
        .padding(.horizontal, inList ? 0 : 18)
        .padding(.vertical, inList ? 0 : 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background { if !inList { RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.card) } }
        .overlay { if !inList { RoundedRectangle(cornerRadius: Radius.group, style: .continuous).strokeBorder(Ink.line) } }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(ask.kind): \(ask.headline)")
    }

    private var header: some View {
        HStack(spacing: 8) {
            Label(ask.kind, systemImage: ask.symbol)
                .labelStyle(.titleAndIcon)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(Ink.ask)
            if let work = ask.workID {
                Text(work).font(TextStyle.mono).foregroundStyle(Ink.tertiary)
            }
            Spacer(minLength: 8)
            Group {
                if let at = ask.openedAt {
                    Text("\(ask.asker.map { "\($0) asked" } ?? "Asked") \(at, format: .relative(presentation: .named))")
                } else if let asker = ask.asker {
                    Text("\(asker) asked")
                }
            }
            .font(TextStyle.caption)
            .foregroundStyle(Ink.tertiary)
        }
    }

    /// The options as plain radio rows, the recommended one first and marked; none is picked until he picks one.
    private var options: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(ask.options.enumerated()), id: \.offset) { index, option in
                let isOn = picked == index
                Button {
                    withMotion(Motion.hover) { picked = index }
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Radio(isOn: isOn).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4.5 }
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(option.replacingOccurrences(of: " (Recommended)", with: "")).foregroundStyle(Ink.label)
                                if index == 0 { Text("Recommended").font(.system(size: 12)).foregroundStyle(Ink.tertiary) }
                            }
                            if ask.descriptions.indices.contains(index), !ask.descriptions[index].isEmpty {
                                Text(ask.descriptions[index]).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.row())
                .accessibilityAddTraits(isOn ? [.isSelected] : [])
                .accessibilityValue(isOn ? "picked" : "")
                .accessibilityHint(index == 0 ? "Recommended" : "")
            }
        }
        .padding(.leading, -10)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Options")
    }

    private var replyField: some View {
        HStack(spacing: 8) {
            TextField(ask.plan == nil ? "Answer in your own words" : "What should change", text: $reply, axis: .vertical)
                .textFieldStyle(.plain)
                .lineLimit(1...5)
                .focused($replyFocused)
                .onSubmit(sendReply)
            SendButton(help: "Send this answer (↩)", isEnabled: !reply.trimmed.isEmpty, action: sendReply)
        }
        .padding(.leading, 12)
        .padding(.trailing, 6)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Ink.window))
        .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(replyFocused ? Ink.accent.opacity(0.6) : Ink.strongLine))
        .onAppear { replyFocused = true }
    }

    /// One primary answer, then at most two quiet ones; the rest is in the ••• menu.
    private var actions: some View {
        HStack(spacing: 8) {
            if let plan = ask.plan {
                primary("Approve and Create \(plural(plan.items.count, "Item"))", symbol: "touchid") {
                    await model.act("plan.approve", ["id": .string(plan.parent), "decision": .string(ask.id)],
                                    done: "\(plural(plan.items.count, "item")) created")
                }
                .help("Asks for Touch ID, then creates the items")
            } else if ask.isChore {
                primary("Done", symbol: nil) { await finish() }
                    .help("Tells the session you did it")
            } else if ask.gate != nil || ask.options.count <= 1 {
                let approve = ask.gate != nil ? ask.approveTitle : (ask.options.first ?? "Approve")
                primary(approve, symbol: ask.gate != nil ? "touchid" : nil) { await answer(ask.gate != nil ? "Approve" : approve) }
                    .help(ask.gate != nil ? "Asks for Touch ID" : "Sends this answer to the session")
            } else {
                primary("Send Answer", symbol: nil) { if let picked { await answer(ask.options[picked]) } }
                    .off(picked == nil ? "Pick an answer first" : nil)
                    .help(picked == nil ? "Pick an answer first" : "Sends the picked option to the session")
            }
            Button(replying ? "Cancel" : ask.plan == nil ? "Reply" : "Ask for Changes") {
                withMotion(Motion.fold) { replying.toggle() }
            }
            .buttonStyle(.secondary)
            .help(ask.plan == nil ? "Answer in your own words" : "Say what should change; nothing is created")
            Spacer(minLength: 8)
            Menu {
                if ask.gate != nil {
                    Button("Reject…") { rejecting = true }
                    if let url = ask.prURL { Link("Open the Pull Request", destination: url) }
                    Divider()
                }
                if ask.card["explain_asked"].isNull {
                    Button("Explain in Plainer Words") {
                        Task { await model.act("decision.explain", ["id": .string(ask.id)], done: "Asked for a plainer explanation") }
                    }
                }
                if let asker = ask.asker, let session = model.liveSessions.first(where: { $0.name == asker }) {
                    Button("Open \(asker)’s Page") { model.showAgent(session.id) }
                }
                if ask.gate == nil && !ask.isChore { Button("Already Done") { Task { await finish() } } }
                Button("Drop This Ask", role: .destructive) {
                    Task { await model.act("decision.drop", ["id": .string(ask.id)], done: "Ask dropped") }
                }
                Divider()
                Button("Copy ID") { copy(ask.id) }
                let commands = ask.card["for_agents"].array.compactMap(\.string)
                if !commands.isEmpty { Button("Copy Commands for an Agent") { copy(commands.joined(separator: "\n")) } }
            } label: {
                Label("More actions for \(ask.id)", systemImage: "ellipsis")
            }
            .menuStyle(.button)
            .buttonStyle(.icon)
            .menuIndicator(.hidden)
            .fixedSize()
            .help(ask.gate != nil ? "Reject, open the pull request, explain, drop and copy" : "Explain, drop and copy")
            .popover(isPresented: $rejecting, arrowEdge: .bottom) { rejectForm }
        }
    }

    @ViewBuilder
    private func primary(_ title: String, symbol: String?, action: @escaping () async -> Void) -> some View {
        let button = ActionButton(action: action) {
            if let symbol { Label(title, systemImage: symbol) } else { Text(title) }
        }
        .buttonStyle(.primary)
        if isFirst { button.keyboardShortcut(.return, modifiers: .command) } else { button }
    }

    private func finish() async {
        await model.act("decision.done", ["id": .string(ask.id)], done: "Marked done")
    }

    private var rejectForm: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Reject this").font(TextStyle.headline)
            TextField("Why (the session reads it)", text: $reason, axis: .vertical)
                .lineLimit(2...5)
                .frame(width: 280)
            HStack {
                Spacer()
                Button("Cancel") { rejecting = false }.buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                Button("Reject") {
                    rejecting = false
                    Task { await answer(reason.trimmed.isEmpty ? "Reject" : "Reject: \(reason.trimmed)") }
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(14)
    }

    /// A plan's reply turns it down with what to change. One already answered for the owner gets that answer replaced.
    private func sendReply() {
        guard let plan = ask.plan else {
            Task { await answer(reply) }
            return
        }
        let change = reply.trimmed
        guard !change.isEmpty else { return }
        guard plan.relayedBy != nil else {
            Task { await answer("Change it: \(change)") }
            return
        }
        Task {
            let args: JSON = ["id": .string(ask.id), "answer": .string("Change it: \(change)"), "reason": .string(change)]
            if await model.act("decision.supersede", args, done: "Asked for changes") {
                reply = ""
                replying = false
            }
        }
    }

    /// Sends the answer; a refused one keeps what was typed.
    private func answer(_ text: String) async {
        let text = text.trimmed
        guard !text.isEmpty, await model.answer(ask.id, text) else { return }
        reply = ""
        replying = false
    }

    private func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }
}

/// Why the last action on this card failed, on the card itself.
private struct InPlaceFailure: View {
    let model: TodayModel
    let id: String

    var body: some View {
        if let failure = model.failure, failure.on == id {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Ink.bad)
                Text(failure.text).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                Button("Dismiss", systemImage: "xmark") { model.failure = nil }
                    .labelStyle(.iconOnly).buttonStyle(.borderless).help("Dismiss")
            }
            .font(TextStyle.callout)
        }
    }
}

/// A plan on its card, in one line: how many items and how long, and how many notes; the plan itself opens in the
/// item panel.
private struct PlanLine: View {
    let model: TodayModel
    let ask: Ask
    let plan: AskPlan

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let by = plan.relayedBy {
                Text("\(by) told loom you said yes. The items are created once you approve here.")
                    .foregroundStyle(Ink.ask).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                Text([plural(plan.items.count, "item"), plan.forecast.nilIfEmpty].compactMap { $0 }.joined(separator: ", "))
                    .foregroundStyle(Ink.label)
                if !plan.notes.isEmpty {
                    Text(plural(plan.notes.count, "note") + " on this plan").foregroundStyle(Ink.tertiary)
                }
                Spacer(minLength: 8)
                Button("Open the Plan") { model.showPlan(ask.id) }
                    .buttonStyle(.quietLink)
                    .help("Shows every item, what it comes after, and the notes, beside the page")
            }
        }
    }
}

/// The whole plan, in the item panel: each item with what it comes after, the forecast, and the notes to read before
/// saying yes.
struct PlanPanel: View {
    let model: TodayModel
    let ask: Ask

    var body: some View {
        if let plan = ask.plan {
            VStack(alignment: .leading, spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        Text(ask.short).font(.system(size: 17, weight: .semibold)).tracking(-0.17).foregroundStyle(Ink.label)
                            .fixedSize(horizontal: false, vertical: true)
                        Text([plural(plan.items.count, "item"), plan.forecast.nilIfEmpty].compactMap { $0 }.joined(separator: ", "))
                            .foregroundStyle(Ink.secondary)
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(plan.items.enumerated()), id: \.offset) { index, item in
                                if index > 0 { Rectangle().fill(Ink.line).frame(height: 1) }
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(item.title).foregroundStyle(Ink.label)
                                    Text(item.facts).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                                }
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.vertical, 8)
                            }
                        }
                        if !plan.notes.isEmpty {
                            VStack(alignment: .leading, spacing: 8) {
                                SectionLabel(plural(plan.notes.count, "note"), top: 4).padding(.horizontal, -10).padding(.bottom, -6)
                                ForEach(plan.notes, id: \.self) { note in
                                    Text(note).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                    }
                    .font(TextStyle.body)
                    .textSelection(.enabled)
                    .padding(.bottom, 30)
                }
                .safeAreaInset(edge: .top, spacing: 0) { Color.clear.frame(height: 52) }
                .overlay(alignment: .top) {
                    HStack {
                        Text("Plan").foregroundStyle(Ink.tertiary)
                        Spacer()
                        IconButton("xmark", help: "Close (Esc)") { model.select(nil) }.padding(.trailing, -8)
                    }
                    .frame(height: 52)
                    .background(Ink.window)
                }
            }
            .padding(.horizontal, 20)
            .onExitCommand { model.select(nil) }
        } else {
            EmptyState(symbol: "checkmark.circle", title: "This plan is answered", detail: "It is no longer waiting on you.")
        }
    }
}

/// A command to run, in a quiet monospaced block with a copy button.
private struct CommandBlock: View {
    let command: String

    var body: some View {
        Text(command)
            .font(.system(size: 12, design: .monospaced))
            .foregroundStyle(Ink.label)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.leading, 12)
            .padding(.trailing, 36)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Ink.fill))
            .overlay(alignment: .topTrailing) { CopyButton(help: "Copy the command") { command }.padding(4) }
    }
}

/// A round choice: a ring, filled in the accent with a dot when picked.
struct Radio: View {
    let isOn: Bool

    var body: some View {
        Circle()
            .strokeBorder(isOn ? Ink.accent : Ink.tertiary, lineWidth: 1.5)
            .frame(width: 15, height: 15)
            .overlay {
                Circle().fill(Ink.accent).frame(width: 7, height: 7)
                    .scaleEffect(isOn ? 1 : 0.4)
                    .opacity(isOn ? 1 : 0)
            }
            .accessibilityHidden(true)
    }
}

/// The facts behind an ask, in one quiet box: a gate's CI, review and reason, the asker's fields with copy buttons,
/// a before and after, and how it will be checked.
struct AskFacts: View {
    let card: JSON

    private var gate: JSON { card["gate"] }
    private var fields: [JSON] { card["fields"].array }

    var body: some View {
        let hasGate = !gate.isNull
        let hasDiff = !card["diff"].isNull
        if hasGate || !fields.isEmpty || hasDiff || card["verify"].string != nil {
            VStack(alignment: .leading, spacing: 6) {
                if hasGate { gateFacts }
                ForEach(Array(fields.enumerated()), id: \.offset) { _, field in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(field["name"].text).foregroundStyle(Ink.tertiary).frame(minWidth: 72, alignment: .leading)
                        Text(field["value"].text).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        CopyButton(help: "Copy \(field["name"].text)") { field["value"].text }
                    }
                }
                if hasDiff {
                    fact("minus.circle", tone: Ink.tertiary, "Before: \(card["diff"]["before"].text)")
                    fact("plus.circle", tone: Ink.tertiary, "After: \(card["diff"]["after"].text)")
                }
                if let verify = card["verify"].string { fact("checklist", tone: Ink.tertiary, "Checked by: \(verify)") }
            }
            .font(TextStyle.callout)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay(alignment: .top) { Rectangle().fill(Ink.line).frame(height: 1) }
            .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
        }
    }

    /// The summary as written: soft-wrapped lines joined into sentences; a bullet only where the text has one.
    private var summary: [(bullet: Bool, text: String)] {
        var out: [(bullet: Bool, text: String)] = []
        for line in gate["summary"].array.compactMap(\.string).map(\.trimmed) where !line.isEmpty {
            if line.hasPrefix("- ") || line.hasPrefix("• ") {
                out.append((true, String(line.dropFirst(2))))
            } else if let last = out.last, !last.bullet || !last.text.hasSuffix(".") {
                out[out.count - 1].text += " " + line
            } else {
                out.append((false, line))
            }
        }
        return out
    }

    @ViewBuilder
    private var gateFacts: some View {
        let ci = gate["ci"].string ?? "unknown"
        let ciOK = ci == "green" || ci == "success" || ci == "passed"
        let ciBad = ci == "red" || ci == "failure" || ci == "failed"
        HStack(spacing: 6) {
            fact(ciOK ? "checkmark.circle.fill" : ciBad ? "xmark.circle.fill" : "clock",
                 tone: ciOK ? Ink.ok : ciBad ? Ink.bad : Ink.tertiary,
                 ciOK ? "CI passed" : ciBad ? "CI failed" : "CI \(ci == "unknown" ? "not reported" : ci.words)")
            if let url = gate["pr_url"].string.flatMap(URL.init(string:)) {
                Link(gate["pr_label"].string ?? "the PR", destination: url).font(TextStyle.callout)
            }
        }
        fact(gate["review_ok"].bool ? "checkmark.circle.fill" : "circle.dashed",
             tone: gate["review_ok"].bool ? Ink.ok : Ink.tertiary,
             "Review: \(gate["review"].text)" + ((gate["rounds"].int ?? 0) > 0 ? " · \(plural(gate["rounds"].int ?? 0, "round"))" : ""))
        if let reason = gate["reason"].string?.nilIfEmpty { fact("info.circle", tone: Ink.tertiary, reason) }
        if let files = gate["files_changed"].int {
            fact("doc.text", tone: Ink.tertiary, plural(files, "file") + " changed" + (gate["domain"].string.map { " · \($0)" } ?? ""))
        }
        ForEach(Array(summary.enumerated()), id: \.offset) { _, part in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                if part.bullet { Text("•").foregroundStyle(Ink.tertiary).frame(width: 14) }
                Text(part.text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.top, 2)
        }
    }

    private func fact(_ symbol: String, tone: Color, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: symbol).font(.system(size: 11, weight: .semibold)).foregroundStyle(tone).frame(width: 14)
            Text(text).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// A question a session asked in the room: the full text and a reply field right under it.
struct QuestionCard: View {
    let message: RoomAsk
    let model: TodayModel
    var inList = false
    @State private var reply = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !inList { head }
            ClampedText(message.text).font(TextStyle.body).foregroundStyle(inList ? Ink.secondary : Ink.label)
            replyBox
            InPlaceFailure(model: model, id: message.id)
        }
        .padding(.horizontal, inList ? 0 : 18)
        .padding(.vertical, inList ? 0 : 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .off(model.acting.contains(message.id) ? "Sending your reply" : nil)
    }

    private var head: some View {
            HStack(spacing: 8) {
                Label("Question", systemImage: "bubble.left").font(.system(size: 11, weight: .semibold)).foregroundStyle(Ink.ask)
                if let work = message.work { Text(work).font(TextStyle.mono).foregroundStyle(Ink.tertiary) }
                Spacer(minLength: 8)
                if let at = message.at.loomDate {
                    Text("\(message.fromName ?? "A session") asked \(at, format: .relative(presentation: .named))")
                        .font(TextStyle.caption).foregroundStyle(Ink.tertiary)
                }
            }
    }

    private var replyBox: some View {
            HStack(spacing: 8) {
                Text("Reply").font(TextStyle.body).foregroundStyle(Ink.tertiary)
                TextField("", text: $reply, prompt: Text("Your answer"), axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...5)
                    .onSubmit(send)
                    .accessibilityLabel("Reply to \(message.fromName ?? "the session")")
                SendButton(help: "Send reply to \(message.fromName ?? "the session") (↩)", isEnabled: !reply.trimmed.isEmpty, action: send)
            }
            .padding(.leading, 12)
            .padding(.trailing, 6)
            .frame(minHeight: 38)
            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(Ink.window))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Ink.strongLine))
    }

    private func send() {
        let text = reply.trimmed
        guard !text.isEmpty else { return }
        Task {
            if await model.act("room.post", ["text": .string(text), "reply_to": .string(message.id)], done: "Reply sent") {
                reply = ""
            }
        }
    }
}

extension String {
    var trimmed: String { trimmingCharacters(in: .whitespacesAndNewlines) }
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

/// Why this window shows no decisions, in the Needs-you slot where they would be: the session that opened it and
/// why the rule exists, or the config that hides them.
struct HiddenCard: View {
    let hidden: JSON
    @State private var explaining = false

    var body: some View {
        switch hidden["reason"].string {
        case "agent_session": agentCard
        default: configCard
        }
    }

    private var session: String { hidden["session"].string ?? "An agent session" }

    private var agentCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            Image(systemName: "lock.fill")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Ink.ask)
                .frame(width: 36, height: 36)
                .background(Circle().fill(Ink.askFill))
                .accessibilityHidden(true)
            Text("Your decisions are hidden in this window").displayStyle().foregroundStyle(Ink.label)
            Text("\(session), one of your agent sessions, opened this copy of Loom. Loom never shows or answers your decisions in a window an agent opened, so no agent can approve its own work.")
                .font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            Text("To see them, quit this window and open Loom from the Dock or Spotlight.")
                .font(TextStyle.body).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button("Quit This Window") { NSApp.terminate(nil) }.buttonStyle(.secondary)
                Button("Why This Rule") { explaining = true }
                    .buttonStyle(.quietLink)
                    .popover(isPresented: $explaining, arrowEdge: .bottom) {
                        Text("An agent that could see your decisions could also answer them, and approve its own merge. Loom tells the windows apart by who started them: a window an agent session started reads the board, the room and insights, but never your asks.")
                            .font(TextStyle.body)
                            .frame(width: 300)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(14)
                    }
            }
            Rectangle().fill(Ink.line).frame(height: 1)
            Text("Boards, the room and insights work here as usual.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surface(Radius.group)
        .accessibilityElement(children: .contain)
    }

    private var command: String { "loom config set self.id <your id>" }

    private var configCard: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "person.crop.circle.badge.questionmark")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(Ink.ask)
                .frame(width: 28, height: 28)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text("Decisions show only to this Mac’s owner").font(TextStyle.headline).foregroundStyle(Ink.label)
                Group {
                    if hidden["reason"].string == "not_owner" {
                        Text("Loom here belongs to \(hidden["me"].text), and this window runs as \(hidden["you"].text). Open Loom as \(hidden["me"].text) to answer their decisions.")
                    } else {
                        Text("Loom on this Mac has no owner set, so it can’t tell your decisions apart. In a terminal, run \(Text(command).font(TextStyle.mono)), then reopen Loom.")
                    }
                }
                .font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 4)
            if hidden["reason"].string != "not_owner" {
                CopyButton(help: "Copy the command") { command }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surface(Radius.group)
    }
}
