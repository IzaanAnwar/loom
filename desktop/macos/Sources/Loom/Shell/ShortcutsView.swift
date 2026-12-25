import SwiftUI

/// Help > Keyboard Shortcuts: every menu command with its keys, from the same list the menus read, then the keys
/// that work inside a page.
struct ShortcutsView: View {
    let model: TodayModel

    /// One line of the list: the keys, and what they do.
    struct Row: Hashable {
        let keys: String
        let what: String

        init(_ keys: String, _ what: String) {
            self.keys = keys
            self.what = what
        }
    }

    /// One menu's commands that have keys.
    struct Menu {
        let menu: String
        let rows: [Row]
    }

    /// Keys a page answers that no menu item stands for.
    static let pageKeys: [Row] = [
        Row("↑ ↓", "Move through a list, search results or a board column"),
        Row("← →", "Move across board columns"),
        Row("↩", "Open the picked item in its own window, run the picked result, or confirm a sheet"),
        Row("esc", "Close search, a sheet or the item panel"),
        Row("⌘↩", "Answer an ask with its first option, or save an edit"),
        Row("tab", "Move between controls (turn on Keyboard Navigation in System Settings to reach every one)"),
    ]

    /// Room's steps, which the Navigate menu adds after its actions.
    static let roomSteps: [Row] = [Row("⌥↑", "Previous Conversation"), Row("⌥↓", "Next Conversation")]

    /// Each menu's commands with their keys, in menu order.
    static func menus(_ actions: [AppAction]) -> [Menu] {
        var menus: [Menu] = []
        for menu in AppAction.Menu.allCases {
            var rows = actions.filter { $0.menu == menu && !$0.shortcutText.isEmpty }.map { Row($0.shortcutText, $0.title) }
            if menu == .navigate { rows += roomSteps }
            if !rows.isEmpty { menus.append(Menu(menu: menu.rawValue, rows: rows)) }
        }
        menus.append(Menu(menu: "Help", rows: [Row("⌘/", "Keyboard Shortcuts")]))
        return menus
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

    private func group(_ title: String, _ rows: [Row]) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title).font(TextStyle.headline).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            ForEach(rows, id: \.self) { row in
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
