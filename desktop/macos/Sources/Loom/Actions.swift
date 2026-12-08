// Menu commands adapted from OpenBoard's AppCommands.swift and PaletteCommands.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// One thing the app can do, with its menu, its shortcut and its line in ⌘K. The menus and the search palette read
/// the same list, so every action has both.
struct AppAction: Identifiable {
    enum Menu: String, CaseIterable { case file = "File", view = "View", navigate = "Navigate", space = "Space", item = "Item" }

    let id: String
    let menu: Menu
    let title: String
    let symbol: String
    let key: KeyEquivalent
    var modifiers: EventModifiers = .command
    var isEnabled = true
    let run: () -> Void

    /// The shortcut as the palette shows it (⇧⌘R).
    var shortcutText: String {
        guard !modifiers.isEmpty else { return "" }
        var text = ""
        if modifiers.contains(.control) { text += "⌃" }
        if modifiers.contains(.option) { text += "⌥" }
        if modifiers.contains(.shift) { text += "⇧" }
        if modifiers.contains(.command) { text += "⌘" }
        switch key {
        case .leftArrow: text += "←"
        case .rightArrow: text += "→"
        case .return: text += "↩"
        case .delete: text += "⌫"
        default: text += String(key.character).uppercased()
        }
        return text
    }
}

extension TodayModel {
    /// Every action, in menu order.
    var actions: [AppAction] {
        let item = selectedItem
        let shared = item?.kind == .shared
        let defaults = UserDefaults.standard
        var list: [AppAction] = [
            AppAction(id: "new", menu: .file, title: "New Shared Item…", symbol: "plus", key: "n") { [self] in create = true },
            AppAction(id: "refresh", menu: .file, title: "Refresh", symbol: "arrow.clockwise", key: "r") { [self] in
                Task { await refresh(); await loadSpaces() }
            },

            AppAction(id: "search", menu: .view, title: "Search or Run a Command…", symbol: "magnifyingglass", key: "k") { [self] in
                search = true
            },
            AppAction(id: "sidebar", menu: .view, title: shell.isSidebarVisible ? "Hide Sidebar" : "Show Sidebar",
                      symbol: "sidebar.left", key: "s") { [self] in toggleSidebar() },
            AppAction(id: "layout", menu: .view, title: "Switch Board and List", symbol: "rectangle.split.3x1", key: "l",
                      modifiers: [.command, .shift]) {
                let current = defaults.choice(SettingKey.workLayout, default: WorkLayout.kanban)
                defaults.set((current == .kanban ? WorkLayout.list : .kanban).rawValue, forKey: SettingKey.workLayout)
            },
            AppAction(id: "filters", menu: .view, title: "Clear Filters", symbol: "line.3.horizontal.decrease.circle", key: "f",
                      modifiers: [.command, .shift], isEnabled: shell.hasFilters) { [self] in shell.clearFilters() },
            AppAction(id: "frame", menu: .view, title: "Page Frame On or Off", symbol: "rectangle.inset.filled", key: "f",
                      modifiers: [.command, .option]) {
                defaults.set(!defaults.bool(forKey: SettingKey.pageFrame), forKey: SettingKey.pageFrame)
            },
            AppAction(id: "cards", menu: .view, title: "Solid or Glass Cards", symbol: "square.on.square", key: "g",
                      modifiers: [.command, .shift]) {
                let current = defaults.choice(SettingKey.cardStyle, default: CardStyle.glass)
                defaults.set((current == .glass ? CardStyle.solid : .glass).rawValue, forKey: SettingKey.cardStyle)
            },
            AppAction(id: "density", menu: .view, title: "Compact or Comfortable Cards", symbol: "rectangle.compress.vertical",
                      key: "d", modifiers: [.command, .shift]) {
                let current = defaults.choice(SettingKey.density, default: CardDensity.comfortable)
                defaults.set((current == .compact ? CardDensity.comfortable : .compact).rawValue, forKey: SettingKey.density)
            },
        ]

        // Pages without their own ⌘ key take ⌥⌘1 to ⌥⌘9 in sidebar order.
        var spare = 0
        for page in Destination.allCases {
            var key = page.shortcut
            var modifiers: EventModifiers = .command
            if key == nil, spare < 9 {
                spare += 1
                key = KeyEquivalent(Character("\(spare)"))
                modifiers = [.command, .option]
            }
            list.append(AppAction(
                id: "page.\(page.rawValue)", menu: .navigate, title: page.title, symbol: page.symbol,
                key: key ?? " ", modifiers: key == nil ? [] : modifiers
            ) { [self] in self.page = page })
        }

        list += [
            AppAction(id: "space.all", menu: .space, title: "Every Space", symbol: "square.grid.2x2", key: "0") { [self] in
                shell.spaceKey = nil
            },
            AppAction(id: "space.next", menu: .space, title: "Next Space", symbol: "chevron.right", key: .rightArrow,
                      modifiers: [.command, .option]) { [self] in showAdjacentSpace(1) },
            AppAction(id: "space.previous", menu: .space, title: "Previous Space", symbol: "chevron.left", key: .leftArrow,
                      modifiers: [.command, .option]) { [self] in showAdjacentSpace(-1) },
            AppAction(id: "space.theme", menu: .space, title: "Edit Space Theme…", symbol: "paintpalette", key: "t",
                      modifiers: [.command, .shift], isEnabled: shell.spaceKey != nil) { [self] in
                shell.isSidebarVisible = true
                shell.editingThemeKey = shell.spaceKey
            },

            AppAction(id: "item.rename", menu: .item, title: "Rename", symbol: "pencil", key: "r", modifiers: [.command, .shift],
                      isEnabled: item != nil) { [self] in shell.renaming = selection },
            AppAction(id: "item.next", menu: .item, title: "Move to Next Lane", symbol: "arrow.right.square", key: "]",
                      isEnabled: canMoveSelection(by: 1)) { [self] in moveSelection(by: 1) },
            AppAction(id: "item.previous", menu: .item, title: "Move to Previous Lane", symbol: "arrow.left.square", key: "[",
                      isEnabled: canMoveSelection(by: -1)) { [self] in moveSelection(by: -1) },
        ]
        for (index, lane) in Lane.allCases.enumerated() {
            list.append(AppAction(
                id: "item.plan.\(lane.rawValue)", menu: .item, title: "Plan for \(lane.title)", symbol: lane.symbol,
                key: KeyEquivalent(Character("\(index + 1)")), modifiers: [.command, .control],
                isEnabled: item != nil && item?.lane != lane
            ) { [self] in
                if let item { Task { await move(item, to: lane, before: nil) } }
            })
        }
        list += [
            AppAction(id: "item.parts", menu: .item, title: "Show Its Parts", symbol: "shippingbox", key: "p",
                      modifiers: [.command, .shift], isEnabled: shared) { [self] in
                guard let item else { return }
                shell.clearFilters()
                shell.moduleFilter = item.id
                page = .shared
            },
            AppAction(id: "item.copy", menu: .item, title: shared ? "Copy Link" : "Copy ID", symbol: "link", key: "c",
                      modifiers: [.command, .shift], isEnabled: item != nil) {
                guard let item else { return }
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(shared ? "loom://item/\(item.id)" : item.id, forType: .string)
            },
            AppAction(id: "item.archive", menu: .item, title: item?.isArchived == true ? "Restore" : "Archive",
                      symbol: "archivebox", key: "a", modifiers: [.command, .control], isEnabled: shared) { [self] in
                guard let item else { return }
                Task { await setArchived(item.id, !item.isArchived) }
            },
            AppAction(id: "item.close", menu: .item, title: "Close Item", symbol: "xmark", key: ".",
                      isEnabled: item != nil) { [self] in select(nil) },
        ]
        return list
    }
}

/// The menu bar: File, View, Navigate, Space and Item, from the same actions ⌘K runs.
struct LoomCommands: Commands {
    let model: TodayModel

    var body: some Commands {
        CommandGroup(replacing: .newItem) { items(.file) }
        CommandGroup(replacing: .sidebar) { items(.view) }
        CommandMenu("Navigate") { items(.navigate) }
        CommandMenu("Space") { items(.space) }
        CommandMenu("Item") { items(.item) }
    }

    @ViewBuilder
    private func items(_ menu: AppAction.Menu) -> some View {
        ForEach(model.actions.filter { $0.menu == menu }) { action in
            if action.modifiers.isEmpty {
                Button(action.title, action: action.run).disabled(!action.isEnabled)
            } else {
                Button(action.title, action: action.run)
                    .keyboardShortcut(action.key, modifiers: action.modifiers)
                    .disabled(!action.isEnabled)
            }
        }
    }
}
