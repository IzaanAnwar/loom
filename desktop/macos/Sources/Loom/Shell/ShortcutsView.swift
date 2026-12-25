import SwiftUI

/// Help > Keyboard Shortcuts: every menu command with its keys, from the same list the menus read, then the keys
/// that work inside a page.
struct ShortcutsView: View {
    let model: TodayModel

    /// Keys a page answers that no menu item stands for.
    static let pageKeys: [(keys: String, what: String)] = [
        ("↑ ↓", "Move through a list, search results or a board column"),
        ("← →", "Move across board columns"),
        ("↩", "Open the picked item in its own window, or run the picked result"),
        ("esc", "Close search, a sheet or the item panel"),
        ("⌥↑ ⌥↓", "Previous or next conversation in Room"),
        ("⌘↩", "Answer an ask with its first option"),
        ("tab", "Move between controls (turn on Keyboard Navigation in System Settings to reach every one)"),
    ]

    /// Each menu's commands with their keys, in menu order.
    static func menus(_ actions: [AppAction]) -> [(menu: String, rows: [(keys: String, what: String)])] {
        AppAction.Menu.allCases.compactMap { menu in
            let rows = actions.filter { $0.menu == menu && !$0.shortcutText.isEmpty }.map { ($0.shortcutText, $0.title) }
            return rows.isEmpty ? nil : (menu.rawValue, rows)
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                ForEach(Self.menus(model.actions), id: \.menu) { menu in
                    group(menu.menu, menu.rows)
                }
                group("In a page", Self.pageKeys)
            }
            .padding(24)
        }
        .frame(minWidth: 460, minHeight: 420)
        .background(Ink.window)
    }

    private func group(_ title: String, _ rows: [(keys: String, what: String)]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(TextStyle.headline).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            ForEach(rows, id: \.what) { row in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(row.keys).font(TextStyle.body.monospacedDigit()).foregroundStyle(Ink.secondary)
                        .frame(width: 72, alignment: .trailing)
                    Text(row.what).font(TextStyle.body).foregroundStyle(Ink.label)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .accessibilityElement(children: .combine)
            }
        }
    }
}

/// Help > Keyboard Shortcuts.
struct ShortcutsCommand: View {
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        Button("Keyboard Shortcuts") { openWindow(id: "shortcuts") }
            .keyboardShortcut("/", modifiers: .command)
    }
}
