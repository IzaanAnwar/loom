import SwiftUI

@main
struct LoomApp: App {
    @NSApplicationDelegateAdaptor private var app: AppDelegate
    @AppStorage(Preference.menuBarShown.rawValue) private var menuBarShown = true
    private var model: TodayModel { app.model }

    var body: some Scene {
        Window("loom", id: "main") {
            WorkspaceView(model: model)
                .escapeStaysInWindow()
                .environment(\.openURL, LinkPolicy.action(model))
                .frame(minWidth: 820, minHeight: 520)
                .modifier(ChosenLook())
        }
        .defaultSize(width: 1280, height: 800)
        .windowStyle(.hiddenTitleBar)
        .commands {
            LoomCommands(model: model)
            TextEditingCommands()
        }

        WindowGroup("Item", id: "item", for: String.self) { $id in
            if let id {
                ItemWindow(model: model, id: id)
                    .escapeStaysInWindow()
                    .environment(\.openURL, LinkPolicy.action(model))
                    .frame(minWidth: 560, minHeight: 480)
                    .modifier(ChosenLook())
            }
        }
        .defaultSize(width: 760, height: 720)

        MenuBarExtra(isInserted: $menuBarShown) {
            MenuBarPanel(model: model).environment(\.openURL, LinkPolicy.action(model)).modifier(ChosenLook())
        } label: {
            MenuBarMark(model: model, attention: app.attention)
        }
        .menuBarExtraStyle(.window)

        Settings {
            SettingsView(model: model).escapeStaysInWindow().environment(\.openURL, LinkPolicy.action(model)).modifier(ChosenLook())
        }
        .windowResizability(.contentMinSize)
    }
}
