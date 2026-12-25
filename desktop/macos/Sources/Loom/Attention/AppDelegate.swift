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

    func applicationWillTerminate(_ notification: Notification) {
        model.stopWatching()
    }
}
