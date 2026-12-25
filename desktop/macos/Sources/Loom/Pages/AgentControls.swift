import SwiftUI

/// An agent or a helper the owner asked to stop, waiting for him to confirm: stopping loses its unsaved work.
nonisolated struct StopRequest: Identifiable, Equatable, Sendable {
    enum Kind: Equatable, Sendable { case session, helper }

    let kind: Kind
    let id: String
    let name: String

    var title: String { "Stop \(name)?" }

    var message: String {
        switch kind {
        case .session: "Its process ends now, and anything it hasn’t saved is lost. loom asks for Touch ID or your password first."
        case .helper: "The helper ends now, and anything it hasn’t saved is lost. loom asks for Touch ID or your password first."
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
    func askToStop(session id: String, name: String) {
        shell.stopping = StopRequest(kind: .session, id: id, name: name)
    }

    func askToStop(helper run: String, name: String) {
        shell.stopping = StopRequest(kind: .helper, id: run, name: name)
    }

    /// Continues a session's conversation in a new terminal tab. When no tab opens, the command is copied and the window
    /// says why, so it is one paste away.
    func resume(session id: String, name: String) async {
        let act = OwnerAct(operation: .sessionResume, args: ["id": .string(id)], done: "Opened \(name) in a terminal tab")
        guard let answer = await answer(act) else { return }
        offerPaste(answer)
    }

    /// Starts a builder on an item in a new terminal tab, or copies the command when no tab opens.
    func startBuilder(_ item: BoardItem) async {
        guard let answer = await answer(.startBuilder(item.id, short: item.short)) else { return }
        offerPaste(answer)
    }

    private func offerPaste(_ answer: JSON) {
        guard answer["opened"].bool == false, let paste = answer["paste"].string else { return }
        Pasteboard.copy(paste)
        notice = "No tab opened (\(answer["not_opened"].text)). The command is copied: paste it in a terminal."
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
            Button("Stop \(request.name)", role: .destructive) {
                Task { await model.perform(request.act) }
            }
            Button("Keep It Running", role: .cancel) {}
        } message: { request in
            Text(request.message)
        }
    }
}

/// Rest or Wake, Stop and Resume for one session: the same controls on its page, in the sidebar's menu and on Agents.
struct SessionControls: View {
    let model: TodayModel
    let id: String
    let name: String
    let isRunning: Bool
    let isResting: Bool
    /// Its conversation can be opened again: it has ended and loom has the command for it.
    var canResume = false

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
                Button("Stop…", role: .destructive) { model.askToStop(session: id, name: name) }
                    .help("End its process: asks you to confirm, then for Touch ID")
            } else if canResume {
                ActionButton("Resume", help: "Continue its conversation in a new terminal tab, in its folder and account") {
                    await model.resume(session: id, name: name)
                }
            }
        }
        .buttonStyle(.secondary)
        .controlSize(.small)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Controls for \(name)")
    }
}
