// The one ask card. Everything the owner needs to answer is on it: what it is, who asked and when, the full ask, why
// it matters, the facts the asker gathered, the options with what each does, and the answer itself. Approving or
// dropping a release or prod gate asks for Touch ID in loom's core, with loom's own words; the card says which
// (`needs_proof`).
import SwiftUI

struct AskCard: View {
    let ask: Ask
    let model: TodayModel
    /// The card the keys are on (the open one in a list) takes ⌘↩, so the shortcut never answers one out of sight.
    var isFirst = false
    /// Open in a list whose line already names it and says who asked: the card shows only what follows.
    var inList = false
    @State private var picked: Int?
    @State private var replying = false
    @State private var reply = ""
    @State private var rejecting = false

    init(ask: Ask, model: TodayModel, isFirst: Bool = false, inList: Bool = false) {
        self.ask = ask
        self.model = model
        self.isFirst = isFirst
        self.inList = inList
        _picked = State(initialValue: AskOptions.recommended(ask.options))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !inList { header }
            // In a list the line above already says the short name; a headline that starts with it shows the rest.
            if let title = inList ? ask.headline.withoutLeading(ask.short) : ask.headline {
                Text(title)
                    .font(inList ? TextStyle.body : TextStyle.title)
                    .foregroundStyle(inList ? Ink.secondary : Ink.label)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let plan = ask.plan {
                PlanLine(model: model, ask: ask, plan: plan)
            } else {
                let isCommand = ask.card["kind"].string == "command"
                if let body = body(isCommand: isCommand) { ClampedText(body).foregroundStyle(Ink.secondary) }
                // Context, not more instruction: lighter than the body, in its own short fold.
                if let why = ask.why { ClampedText("Why now: \(why)", lines: 3).foregroundStyle(Ink.tertiary) }
                if isCommand { CommandBlock(command: ask.command) }
            }
            AskFacts(card: ask.card)
            if ask.gate == nil && ask.plan == nil && ask.options.count > 1 {
                AskOptions(options: ask.options, descriptions: ask.descriptions, picked: $picked)
            }
            if replying {
                ReplyField(placeholder: ask.plan == nil ? "Answer in your own words" : "What should change", text: $reply,
                           sendHelp: "Send this answer", takesFocus: true, send: sendReply)
                    .transition(.reducible(.opacity))
            }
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

    /// What the ask says under its title; a first line that only repeats the title is left out. A command's own line is
    /// shown apart, in its block, and why it matters now under it.
    private func body(isCommand: Bool) -> String? {
        let said = isCommand ? ask.commandLeadIn : ask.ask == ask.headline ? nil : ask.ask
        let text = [ask.situation, said].compactMap { $0 }.joined(separator: "\n\n").withoutLeading(ask.headline, ask.short)
        return text.flatMap { Self.withoutEchoes($0, of: ask.headline) }
    }

    /// The text without a paragraph's opening sentence that only says the headline again in other words: most of its
    /// words are the headline's. Nil when nothing else is left.
    static func withoutEchoes(_ text: String, of headline: String) -> String? {
        func words(_ text: some StringProtocol) -> [String] {
            text.lowercased().split { $0.isWhitespace || "(),:;.?!".contains($0) }.map(String.init).filter { $0.count > 2 }
        }
        let named = Set(words(headline))
        let paragraphs = text.components(separatedBy: "\n\n").compactMap { paragraph -> String? in
            guard let end = paragraph.firstIndex(where: { ".?!\n".contains($0) }) else { return paragraph }
            let opening = words(paragraph[...end])
            let echoed = opening.filter(named.contains).count
            guard opening.count >= 3, Double(echoed) >= Double(opening.count) * 0.6 else { return paragraph }
            let rest = paragraph[paragraph.index(after: end)...].trimmingCharacters(in: .whitespacesAndNewlines)
            return rest.isEmpty ? nil : rest
        }
        return paragraphs.isEmpty ? nil : paragraphs.joined(separator: "\n\n")
    }

    private var header: some View {
        HStack(spacing: 8) {
            Label(ask.kind, systemImage: ask.symbol)
                .labelStyle(.titleAndIcon)
                .font(TextStyle.eyebrow)
                .foregroundStyle(Ink.ask)
            if let work = ask.workID {
                Text(work).font(TextStyle.itemID).foregroundStyle(Ink.tertiary)
            }
            Spacer(minLength: 8)
            Group {
                if let at = ask.openedAt {
                    Text("\(ask.asker.map { "\($0) asked" } ?? "Asked") \(ago(at))")
                } else if let asker = ask.asker {
                    Text("\(asker) asked")
                }
            }
            .font(TextStyle.caption)
            .foregroundStyle(Ink.tertiary)
        }
    }


    /// One primary answer, then at most two quiet ones; the rest is in the ••• menu.
    private var actions: some View {
        HStack(spacing: 8) {
            if let plan = ask.plan {
                primary("Approve and Create \(plural(plan.items.count, "Item"))", symbol: ask.approveSymbol, help: ask.approveHelp) {
                    await model.act(.planApprove, ["id": .string(plan.parent), "decision": .string(ask.id)],
                                    done: "\(plural(plan.items.count, "item")) created")
                }
            } else if ask.isReadyToMerge {
                // loom closes the line when it sees the PR merged, so the command is what the owner needs from it.
                primary("Copy Command", symbol: nil, help: "Copies \(ask.command); the line goes once loom sees the merge") {
                    Pasteboard.copy(ask.command)
                }
            } else if ask.isChore {
                primary("Done", symbol: nil, help: "Tells the session you did it") { await finish() }
            } else if ask.gate != nil || ask.options.count <= 1 {
                let approve = ask.gate != nil ? ask.approveTitle : (ask.options.first ?? "Approve")
                primary(approve, symbol: ask.approveSymbol, help: ask.gate != nil ? ask.approveHelp : "Sends this answer to the session") {
                    await answer(ask.gate != nil ? "Approve" : approve)
                }
            } else {
                // Until an option is picked it is a plain button: a primary one that does nothing reads as broken.
                let help = picked == nil ? "Pick an answer first"
                    : askerStopped ? "\(ask.asker ?? "Its session") has stopped: it reads this answer when it starts again"
                    : "Sends the picked option to the session"
                primary("Send Answer", symbol: nil, help: help, isPlain: picked == nil) { if let picked { await answer(ask.options[picked]) } }
                    .off(picked == nil ? "Pick an answer first" : nil)
                // With nothing picked yet (none is recommended), ⌘↩ sends the first option.
                if isFirst, picked == nil, !model.search, let first = ask.options.first {
                    Button("Send \(first)") { Task { await answer(first) } }
                        .keyboardShortcut(.return, modifiers: .command)
                        .opacity(0)
                        .allowsHitTesting(false)
                        .frame(width: 0, height: 0)
                        .accessibilityHidden(true)
                }
            }
            Button(replying ? "Cancel" : ask.plan == nil ? "Reply" : "Ask for Changes") {
                withMotion(replying ? Motion.shut : Motion.fold) { replying.toggle() }
            }
            .buttonStyle(.aside)
            .help(ask.plan == nil ? "Answer in your own words" : "Say what should change; nothing is created")
            // Beside the answers it belongs to, not across the card.
            Menu {
                if ask.gate != nil { Button("Reject…") { rejecting = true } }
                if let url = ask.prURL { Link("Open the Pull Request", destination: url) }
                if ask.gate != nil || ask.prURL != nil { Divider() }
                if ask.card["explain_asked"].isNull {
                    Button("Explain in Plainer Words") {
                        Task { await model.act(.decisionExplain, ["id": .string(ask.id)], done: "Asked for a plainer explanation") }
                    }
                }
                if let asker = ask.asker, let session = model.session(named: asker) {
                    Button("Open \(asker)’s Page") { model.showAgent(session.id) }
                }
                if ask.isReadyToMerge {
                    Button("Mark Done") { Task { await finish() } }
                } else if ask.gate == nil && !ask.isChore {
                    Button("Already Done") { Task { await finish() } }
                }
                Button(role: .destructive) {
                    Task { await model.act(.decisionDrop, ["id": .string(ask.id)], done: ask.dropDone) }
                } label: {
                    if let symbol = ask.dropSymbol { Label(ask.dropTitle, systemImage: symbol) } else { Text(ask.dropTitle) }
                }
                .help(ask.dropNeedsProof ? "Asks for Touch ID, then lets it through" : "")
                Divider()
                Button("Copy ID") { Pasteboard.copy(ask.id) }
                let commands = ask.card["for_agents"].array.compactMap(\.string)
                if !commands.isEmpty { Button("Copy Commands for an Agent") { Pasteboard.copy(commands.joined(separator: "\n")) } }
            } label: {
                Label("More actions for \(ask.id)", systemImage: "ellipsis")
            }
            .menuStyle(.button)
            .buttonStyle(.icon)
            .menuIndicator(.hidden)
            .fixedSize()
            .help("More")
            .accessibilityHint(ask.gate != nil ? "Reject, open the pull request, explain, let it through and copy" : "Explain, drop and copy")
            .popover(isPresented: $rejecting, arrowEdge: .bottom) {
                RejectForm(cancel: { rejecting = false }) { reason in
                    rejecting = false
                    Task { await answer(reason.isEmpty ? "Reject" : "Reject: \(reason)") }
                }
            }
            Spacer(minLength: 0)
        }
    }

    @ViewBuilder
    private func primary(_ title: String, symbol: String?, help: String, isPlain: Bool = false,
                         action: @escaping () async -> Void) -> some View {
        // The keyed ask answers with ⌘↩, and its button says so once there is something to send. Search takes ⌘↩
        // while it is open, so the ask lets it go.
        let hint = isFirst && !isPlain
        let button = ActionButton(help: help, action: action) {
            HStack(spacing: 6) {
                if let symbol { Label(title, systemImage: symbol) } else { Text(title) }
                if hint { Text("⌘↩").font(TextStyle.footnote).opacity(0.6).accessibilityHidden(true) }
            }
        }
        .buttonStyle(isPlain ? .secondary : .primary)
        button.keyboardShortcut(isFirst && !model.search ? KeyboardShortcut(.return, modifiers: .command) : nil)
    }

    private var askerStopped: Bool {
        model.session(named: ask.asker)?.endedAt != nil
    }

    private func finish() async {
        await model.act(.decisionDone, ["id": .string(ask.id)], done: "Marked done")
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
            if await model.act(.decisionSupersede, args, done: "Asked for changes") {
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
}

/// Why the last action on this card failed, on the card itself.
struct InPlaceFailure: View {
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

/// A command to run, in a quiet monospaced block with a copy button.
private struct CommandBlock: View {
    let command: String

    var body: some View {
        Text(command)
            .font(TextStyle.code)
            .foregroundStyle(Ink.label)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.leading, 12)
            .padding(.trailing, 36)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
            .overlay(alignment: .topTrailing) { CopyButton(help: "Copy the command") { command }.padding(4) }
    }
}
