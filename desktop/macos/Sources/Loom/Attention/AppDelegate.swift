import AppKit

/// Holds the app's one model and starts following loom at launch, so the Dock badge, the menu bar and notifications
/// keep up with no window open.
final class AppDelegate: NSObject, NSApplicationDelegate {
    let model = TodayModel()
    private(set) lazy var attention = Attention(model: model, outlet: SystemAlerts.available ? SystemAlerts() : NoAlerts())

    /// A notification's action that launches the app arrives right after launch, so its handler is set before.
    func applicationWillFinishLaunching(_ notification: Notification) {
        Attention.current = attention
        attention.start()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        model.keepWatching()
    }

    /// An answer still waiting for Undo goes now, since he pressed Send. If one can't go, or he typed words he didn't
    /// send, he says whether to quit.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard model.drafts.unsettled else { return .terminateNow }
        Task { @MainActor in
            let left = await model.drafts.settle()
            sender.reply(toApplicationShouldTerminate: left.isEmpty || Self.quitAnyway(left))
        }
        return .terminateLater
    }

    @MainActor private static func quitAnyway(_ left: [String]) -> Bool {
        let alert = NSAlert()
        alert.messageText = "Quit with answers not sent?"
        alert.informativeText = left.joined(separator: "\n")
        alert.addButton(withTitle: "Stay")
        alert.addButton(withTitle: "Quit Anyway")
        return alert.runModal() == .alertSecondButtonReturn
    }

    func applicationWillTerminate(_ notification: Notification) {
        model.stopWatching()
    }
}
