// Window and menu structure adapted from OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

@main
struct LoomApp: App {
    @State private var model = TodayModel()

    var body: some Scene {
        Window("Loom", id: "main") {
            WorkspaceView(model: model)
                .frame(minWidth: 820, minHeight: 520)
                .modifier(Themed())
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1180, height: 760)
        .restorationBehavior(.disabled)
        .commands { LoomCommands(model: model) }

        Window("Docs", id: "docs") {
            ItemHost(model: model) { DocsPage(model: model) }
                .frame(minWidth: 720, minHeight: 480)
                .modifier(Themed())
        }
        .defaultSize(width: 900, height: 640)

        Settings {
            SettingsView(model: model).modifier(Themed())
        }
    }
}
