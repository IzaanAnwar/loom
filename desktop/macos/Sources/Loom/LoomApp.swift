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
                Button("Today") { model.page = .today }.keyboardShortcut("1")
                Button("Shared Board") { model.page = .shared }.keyboardShortcut("2")
                Button("Agent Board") { model.page = .agent }.keyboardShortcut("3")
                Button("Search or Run a Command…") { model.search = true }.keyboardShortcut("k")
            }
        }

        Settings { SettingsView(model: model) }
    }
}
