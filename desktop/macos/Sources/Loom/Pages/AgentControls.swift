import SwiftUI

/// An agent or a helper the owner asked to stop, waiting for him to confirm: stopping loses its unsaved work.
nonisolated struct StopRequest: Identifiable, Equatable, Sendable {
    enum Kind: Equatable, Sendable { case session, helper }

    let kind: Kind
    let id: String
    let name: String
    /// What it is working on, as its row says.
    var doing: String?

    var title: String { "Stop \(name)?" }

    var message: String {
        let on = doing.map { "\(name) is working on: \($0)\n\n" } ?? ""
        switch kind {
        case .session: return on + "Its process ends now, and anything it hasn’t saved is lost. loom asks for Touch ID or your password first, naming the process it stops."
        case .helper: return on + "The helper ends now, and anything it hasn’t saved is lost. loom asks for Touch ID or your password first, naming the process it stops."
        }
    }
}

extension StopRequest {
    @MainActor var act: OwnerAct {
        kind == .session ? .stop(session: id, name: name) : .stop(helper: id, name: name)
    }
}

extension TodayModel {
    /// Asks the owner to confirm stopping a session; the window shows the question.
    func askToStop(session id: String, name: String, doing: String? = nil) {
        shell.stopping = StopRequest(kind: .session, id: id, name: name, doing: doing)
    }

    func askToStop(helper run: String, name: String, doing: String? = nil) {
        shell.stopping = StopRequest(kind: .helper, id: run, name: name, doing: doing)
    }

    /// Continues a session's conversation in a new terminal tab. When no tab opens, the window says why and offers
    /// the command to copy; the clipboard is never written unasked.
    func resume(session id: String, name: String) async {
        let act = OwnerAct(operation: .sessionResume, args: ["id": .string(id)], done: "Opened \(name) in a terminal tab")
        guard let answer = await answer(act) else { return }
        offerCommand(answer, title: "Resume \(name) in a terminal", button: "Copy Resume Command")
    }

    /// Starts a builder on an item in a new terminal tab, or offers the command when no tab opens.
    func startBuilder(_ item: BoardItem) async {
        guard let answer = await answer(.startBuilder(item.id, short: item.short)) else { return }
        offerCommand(answer, title: "Start a builder on “\(item.short)”", button: "Copy Builder Command")
    }

    private func offerCommand(_ answer: JSON, title: String, button: String) {
        guard answer["opened"].bool == false, let command = answer["paste"].string else { return }
        notice = nil
        shell.itemSheet = .command(CommandOffer(title: title, why: answer["not_opened"].text, command: command, button: button))
    }
}

/// A command loom couldn't run in a tab of its own, offered to copy: why no tab opened, the command, and the button.
nonisolated struct CommandOffer: Equatable, Sendable {
    let title: String
    let why: String
    let command: String
    let button: String
}

/// Shows a command to paste in a terminal; the button copies it and says so.
struct CommandSheet: View {
    let model: TodayModel
    let offer: CommandOffer
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(offer.title).font(TextStyle.heading).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            Text("No terminal tab opened: \(offer.why). Paste this in a terminal instead.")
                .font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            Text(offer.command).font(TextStyle.mono).foregroundStyle(Ink.label).textSelection(.enabled)
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.fill))
            HStack {
                Spacer()
                Button("Close", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                Button(offer.button) {
                    Pasteboard.copy(offer.command)
                    model.notice = "Copied. Paste it in a terminal."
                    dismiss()
                }
                .buttonStyle(.primary)
                .keyboardShortcut(.defaultAction)
            }
        }
        .buttonStyle(.secondary)
        .padding(20)
        .frame(width: Metrics.sheet)
    }
}

/// Asks before an agent or helper is stopped, over the whole window.
struct StopConfirmation: ViewModifier {
    let model: TodayModel

    func body(content: Content) -> some View {
        let request = model.shell.stopping
        content.confirmationDialog(request?.title ?? "", isPresented: Binding(
            get: { model.shell.stopping != nil },
            set: { if !$0 { model.shell.stopping = nil } }
        ), presenting: request) { request in
            // Keep It Running comes first, so Return keeps it; stopping takes a click and then Touch ID.
            Button("Keep It Running", role: .cancel) {}
                .keyboardShortcut(.defaultAction)
            Button("Stop \(request.name)", role: .destructive) {
                Task { await model.perform(request.act) }
            }
        } message: { request in
            Text(request.message)
        }
    }
}

/// Whether an ended session can be resumed, and why not.
enum ResumeOffer: Equatable {
    /// Nothing to show: it still runs, or its page doesn't know.
    case none
    case ready
    /// Resume shows, off, with why.
    case off(String)
}

/// Rest or Wake, Stop and Resume for one session: the same controls on its page, in the sidebar's menu and on Agents.
struct SessionControls: View {
    let model: TodayModel
    let id: String
    let name: String
    let isRunning: Bool
    let isResting: Bool
    var resume = ResumeOffer.none
    /// What it is working on, for the Stop question.
    var doing: String?

    var body: some View {
        HStack(spacing: 6) {
            if isRunning {
                if isResting {
                    ActionButton("Wake", help: "Deliver what waited for it and let broadcasts reach it again") {
                        await model.perform(.wake(session: id, name: name))
                    }
                } else {
                    ActionButton("Rest", help: "Hold broadcasts for it as a digest; your messages and new work still reach it") {
                        await model.perform(.rest(session: id, name: name))
                    }
                }
                Button("Stop…", role: .destructive) { model.askToStop(session: id, name: name, doing: doing) }
                    .buttonStyle(.danger)
                    .help("End its process: asks you to confirm, then for Touch ID")
                    .accessibilityLabel("Stop \(name)")
            } else if resume != .none {
                ActionButton("Resume", help: resumeHelp) {
                    await model.resume(session: id, name: name)
                }
                .disabled(resume != .ready)
            }
        }
        .buttonStyle(.secondary)
        .controlSize(.small)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Controls for \(name)")
    }

    private var resumeHelp: String {
        if case .off(let why) = resume { return "Can’t resume: \(why)" }
        return "Continue its conversation in a new terminal tab, in its folder and account"
    }
}
