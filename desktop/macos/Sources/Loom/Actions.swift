import AppKit
import SwiftUI

/// One thing the app can do, with its menu, its shortcut and its line in search (⌘K). The menus and the results read
/// the same list, so every action has both.
struct AppAction: Identifiable {
    enum Menu: String, CaseIterable { case file = "File", view = "View", navigate = "Navigate", space = "Repo", item = "Item" }

    let id: String
    let menu: Menu
    let title: String
    let symbol: String
    let key: KeyEquivalent
    var modifiers: EventModifiers = .command
    var isEnabled = true
    let run: () -> Void

    /// The shortcut as the results show it (⇧⌘R).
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
        // Only Work shows one repo at a time.
        let picksRepo = page == .work && !shell.spaces.isEmpty
        var list: [AppAction] = [
            AppAction(id: "new", menu: .file, title: "New Item…", symbol: "plus", key: "n") { [self] in createLocal = true },
            AppAction(id: "new.shared", menu: .file, title: "New Shared Item…", symbol: "person.2", key: "n", modifiers: [.command, .shift],
                      isEnabled: canShare) { [self] in create = true },
            AppAction(id: "refresh", menu: .file, title: "Refresh", symbol: "arrow.clockwise", key: "r") { [self] in
                Task { await refresh(); await loadSpaces() }
            },
            AppAction(id: "health.clean", menu: .file, title: "Free Up Space…", symbol: "externaldrive", key: "f",
                      modifiers: [.command, .option], isEnabled: client != nil && !sheetUp) { [self] in
                if !Self.sheetIsOpen { healthSheet = .clean }
            },
            AppAction(id: "health.idle", menu: .file, title: "Stop Idle Processes…", symbol: "stop.circle", key: "e",
                      modifiers: [.command, .option], isEnabled: client != nil && !sheetUp) { [self] in
                if !Self.sheetIsOpen { healthSheet = .idle }
            },

            AppAction(id: "search", menu: .view, title: "Search or Run a Command…", symbol: "magnifyingglass", key: "k") { [self] in
                search = true
            },
            AppAction(id: "sidebar", menu: .view, title: shell.sidebarShown ? "Hide Sidebar" : "Show Sidebar",
                      symbol: "sidebar.left", key: "s", modifiers: [.command, .control]) { [self] in toggleSidebar() },
            AppAction(id: "panel", menu: .view, title: selection == nil ? "Show Item Panel" : "Hide Item Panel",
                      symbol: "sidebar.right", key: "i", modifiers: [.command, .option],
                      isEnabled: selection != nil || lastSelection != nil) { [self] in togglePanel() },
            AppAction(id: "layout", menu: .view, title: shell.layout == .list ? "Show as Board" : "Show as List",
                      symbol: "rectangle.split.3x1", key: "l", modifiers: [.command, .shift],
                      // Since You Looked is a list only, and its List/Board control is hidden there.
                      isEnabled: page == .work && shell.grouping != .changes) { [self] in
                shell.layout = shell.layout == .list ? .board : .list
            },
            AppAction(id: "filters", menu: .view, title: "Clear Filters", symbol: "line.3.horizontal.decrease.circle", key: "f",
                      modifiers: [.command, .shift], isEnabled: shell.hasFilters) { [self] in shell.clearFilters() },
        ]

        for page in Destination.places {
            list.append(AppAction(id: "page.\(page.rawValue)", menu: .navigate, title: page.title, symbol: page.symbol,
                                  key: page.shortcut) { [self] in self.page = page })
        }

        list += [
            AppAction(id: "space.all", menu: .space, title: "All Repos", symbol: "square.grid.2x2", key: "0",
                      isEnabled: picksRepo) { [self] in
                shell.spaceKey = nil
            },
            AppAction(id: "space.asks", menu: .space, title: shell.asksOnly ? "Show Every Item" : "Show Only Items That Ask You",
                      symbol: "questionmark.bubble", key: "a", modifiers: [.command, .shift], isEnabled: page == .work) { [self] in
                shell.asksOnly.toggle()
            },
            AppAction(id: "space.stale", menu: .space, title: shell.staleOnly ? "Show Every Item" : "Show Only Stale Items",
                      symbol: "hourglass", key: "t", modifiers: [.command, .control], isEnabled: page == .work) { [self] in
                shell.staleOnly.toggle()
                if shell.staleOnly, shell.grouping == .shared || shell.grouping == .finished { shell.grouping = .status }
            },
            AppAction(id: "space.next", menu: .space, title: "Next Repo", symbol: "chevron.right", key: .rightArrow,
                      modifiers: [.command, .option], isEnabled: picksRepo) { [self] in showAdjacentSpace(1) },
            AppAction(id: "space.previous", menu: .space, title: "Previous Repo", symbol: "chevron.left", key: .leftArrow,
                      modifiers: [.command, .option], isEnabled: picksRepo) { [self] in showAdjacentSpace(-1) },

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
                shell.grouping = .shared
                page = .work
            },
            AppAction(id: "item.copy", menu: .item, title: "Copy Link", symbol: "link", key: "c",
                      modifiers: [.command, .shift], isEnabled: item != nil) {
                guard let item else { return }
                Pasteboard.copy(item.link)
            },
            AppAction(id: "item.archive", menu: .item, title: item?.isArchived == true ? "Restore" : "Archive",
                      symbol: "archivebox", key: "a", modifiers: [.command, .control], isEnabled: shared) { [self] in
                guard let item else { return }
                Task { await setArchived(item.id, !item.isArchived) }
            },
            AppAction(id: "item.window", menu: .item, title: "Open in Window", symbol: "macwindow", key: "o",
                      isEnabled: selection != nil) { [self] in if let selection { openWindow(selection) } },
            AppAction(id: "item.close", menu: .item, title: "Close Item", symbol: "xmark", key: ".",
                      isEnabled: item != nil) { [self] in select(nil) },
            // ⇧⌘G is Find Previous and ⇧⌘T Show Fonts on the Mac, so these take ⌃⌘.
            AppAction(id: "item.give", menu: .item, title: "Give to…", symbol: "arrow.right.circle", key: "g",
                      modifiers: [.command, .control], isEnabled: item?.kind == .agent && item?.isOpen == true) { [self] in
                if let item { shell.itemSheet = .give(item) }
            },
            AppAction(id: "item.builder", menu: .item, title: "Start a Builder", symbol: "hammer", key: "b",
                      modifiers: [.command, .shift], isEnabled: item?.kind == .agent && item?.isOpen == true) { [self] in
                if let item { Task { await startBuilder(item) } }
            },
            AppAction(id: "item.snooze", menu: .item, title: "Snooze Until…", symbol: "moon.zzz", key: "z",
                      modifiers: [.command, .control], isEnabled: !leverIDs.isEmpty) { [self] in shell.itemSheet = .snooze(leverIDs) },
            AppAction(id: "item.cancel", menu: .item, title: "Cancel Item…", symbol: "xmark.circle", key: .delete,
                      modifiers: [.command, .option], isEnabled: !leverIDs.isEmpty) { [self] in shell.itemSheet = .cancel(leverIDs) },
            AppAction(id: "item.qa", menu: .item, title: "Record QA Check…", symbol: "checkmark.seal", key: "e",
                      modifiers: [.command, .control], isEnabled: item?.kind == .agent && item?.isOpen == true) { [self] in
                if let item { shell.itemSheet = .qa(item) }
            },
            AppAction(id: "item.why", menu: .item, title: "Why This Stage?", symbol: "questionmark.circle", key: "y",
                      modifiers: [.command, .control], isEnabled: item?.kind == .agent) { [self] in
                if let item { shell.itemSheet = .why(item) }
            },
        ]
        return list
    }
}

extension TodayModel {
    /// The open agent items a lever from the Item menu acts on: those picked on Work, else the open one.
    var leverIDs: [String] {
        let open = agentItems.filter(\.isOpen)
        let picked = shell.picks.ordered(open.map(\.id))
        if !picked.isEmpty { return picked }
        guard let item = selectedItem, item.kind == .agent, item.isOpen else { return [] }
        return [item.id]
    }
}

/// The menu bar: File, View, Navigate, Repo and Item, from the same actions ⌘K runs.
struct LoomCommands: Commands {
    let model: TodayModel

    var body: some Commands {
        CommandGroup(replacing: .newItem) { items(.file) }
        CommandGroup(replacing: .sidebar) { items(.view) }
        CommandMenu("Navigate") {
            items(.navigate)
            RoomStepCommands()
        }
        CommandMenu("Repo") { items(.space) }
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

extension TodayModel {
    /// A second sheet would queue behind the one up and show later, so actions that open one wait while one is up.
    var sheetUp: Bool { create || healthSheet != nil || previewedHit != nil }

    /// Whether any window shows a sheet now, the ones pages open themselves too.
    static var sheetIsOpen: Bool { NSApplication.shared.windows.contains { $0.attachedSheet != nil } }
}
