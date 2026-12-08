// Window and menu structure adapted from OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

@main
struct LoomApp: App {
    @State private var model = TodayModel()

    var body: some Scene {
        Window("Loom", id: "main") {
            WorkspaceView(model: model)
                .frame(minWidth: 720, minHeight: 470)
        }
        .defaultSize(width: 1050, height: 720)
        .restorationBehavior(.disabled)
        .commands {
            CommandGroup(replacing: .newItem) {
                Button("New Shared Item…") { model.create = true }.keyboardShortcut("n")
            }
            CommandMenu("Navigate") {
                ForEach(Destination.allCases) { page in
                    if let key = page.shortcut {
                        Button(page.title) { model.page = page }.keyboardShortcut(key)
                    } else {
                        Button(page.title) { model.page = page }
                    }
                }
                Divider()
                Button("Search or Run a Command…") { model.search = true }.keyboardShortcut("k")
            }
        }

        Settings { SettingsView(model: model) }
    }
}
