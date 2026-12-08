// Window structure adapted from OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

@main
struct LoomApp: App {
    var body: some Scene {
        Window("Loom", id: "main") {
            TodayView()
                .frame(minWidth: 620, minHeight: 470)
        }
        .defaultSize(width: 1000, height: 720)
        .restorationBehavior(.disabled)
    }
}
