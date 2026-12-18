// Window and menu structure adapted from OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

@main
struct LoomApp: App {
    @State private var model = TodayModel()

    var body: some Scene {
        Window("Loom", id: "main") {
            WorkspaceView(model: model)
                .environment(\.openURL, LinkPolicy.action(model))
                .frame(minWidth: 820, minHeight: 520)
                .modifier(Themed())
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
                    .environment(\.openURL, LinkPolicy.action(model))
                    .frame(minWidth: 560, minHeight: 480)
                    .modifier(Themed())
            }
        }
        .defaultSize(width: 760, height: 720)

        Settings {
            SettingsView(model: model).environment(\.openURL, LinkPolicy.action(model)).modifier(Themed())
        }
    }
}
