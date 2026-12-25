// The one ask card. Everything the owner needs to answer is on it: what it is, who asked and when, the full ask, why
// it matters, the facts the asker gathered, the options with what each does, and the answer itself. Approving or
// dropping a release or prod gate asks for Touch ID in loom's core, with loom's own words; the card says which
// (`needs_proof`).
import SwiftUI

struct AskCard: View {
    let ask: Ask
    let model: TodayModel
    /// Open in a list whose line already names it and says who asked: the card shows only what follows.
    var inList = false
    @State private var rejecting = false

    init(ask: Ask, model: TodayModel, inList: Bool = false) {
        self.ask = ask
        self.model = model
        self.inList = inList
    }

    /// The answer being made lives in the model's draft, which the keys, VoiceOver and Undo share.
    private var draft: Draft { model.drafts[ask.id] }
    private var need: Need { Need(kind: .ask(ask)) }
    private var isQuestion: Bool { NeedList.asksQuestion(ask, in: model.snapshot) }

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
            if isQuestion {
                AskOptions(options: ask.options, descriptions: ask.descriptions,
                           picked: Binding(get: { draft.pick }, set: { model.drafts.pick(ask.id, $0) }))
            }
            if draft.changed {
                Label("This question changed", systemImage: "exclamationmark.circle")
                    .font(TextStyle.callout)
                    .foregroundStyle(Ink.ask)
            }
            if draft.words != nil {
                ReplyField(placeholder: ask.plan == nil ? "Answer in your own words" : "What should change",
                           text: Binding(get: { draft.words ?? "" }, set: { model.drafts.setWords(ask.id, $0) }),
                           sendHelp: "Send this answer", takesFocus: true, hasButton: false) {
                    model.drafts.sendWords(need)
                }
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
        return [ask.situation, said].compactMap { $0 }.joined(separator: "\n\n").withoutLeading(ask.headline, ask.short)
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
            } else if !isQuestion {
                let approve = ask.gate != nil ? ask.approveTitle : (ask.options.first ?? "Approve")
                primary(approve, symbol: ask.approveSymbol, help: ask.gate != nil ? ask.approveHelp : "Sends this answer to the session") {
                    send(ask.gate != nil ? "Approve" : approve)
                }
            }
            if isQuestion || draft.words != nil { sendButton }
            Button(draft.words != nil ? "Cancel" : ask.plan == nil ? "Reply" : "Ask for Changes") {
                let replying = draft.words != nil
                withMotion(replying ? Motion.shut : Motion.fold) { model.drafts.setWords(ask.id, replying ? nil : "") }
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
                    send(reason.isEmpty ? "Reject" : "Reject: \(reason)")
                }
            }
            Spacer(minLength: 0)
        }
    }

    /// The one Send: it says what goes, his words over his pick, and is off until there is either. ⌘Return is its own
    /// shortcut while its row is open, so the key does exactly what a click does; an approval takes no shortcut.
    private var sendButton: some View {
        let choice = model.drafts.sending(need, in: model.snapshot)
        let title = choice.map { $0.isWords ? "Send reply" : "Send “\($0.label)”" } ?? "Send"
        let help = choice == nil ? "Pick an answer or write a reply"
            : askerStopped ? "\(ask.asker ?? "Its session") has stopped: it reads this answer when it starts again"
            : "Sends it to the session, with 10 seconds to undo"
        let keyed = model.openNeed == ask.id && ask.card["kind"].string != "approval"
        // Until there is something to send it is a plain button: a primary one that does nothing reads as broken.
        // What goes is read again at the press, so it is what the button says now.
        return primary(title, symbol: nil, help: help, isPlain: choice == nil) {
            if let choice = model.drafts.sending(need, in: model.snapshot) { model.drafts.send(choice, for: ask.id) }
        }
        .off(choice == nil ? "Pick an answer or write a reply" : nil)
        .keyboardShortcut(keyed ? KeyboardShortcut(.return, modifiers: .command) : nil)
    }

    @ViewBuilder
    private func primary(_ title: String, symbol: String?, help: String, isPlain: Bool = false,
                         action: @escaping () async -> Void) -> some View {
        ActionButton(help: help, action: action) {
            if let symbol { Label(title, systemImage: symbol) } else { Text(title) }
        }
        .buttonStyle(isPlain ? .secondary : .primary)
    }

    private var askerStopped: Bool {
        model.session(named: ask.asker)?.endedAt != nil
    }

    private func finish() async {
        await model.act(.decisionDone, ["id": .string(ask.id)], done: "Marked done")
    }

    /// Sends the answer `text` the way every answer goes (`Drafts.send`), if the row offers it.
    private func send(_ text: String) {
        guard let choice = NeedChoice.answer(text.trimmed, of: need, in: model.snapshot) else { return }
        model.drafts.send(choice, for: ask.id)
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
