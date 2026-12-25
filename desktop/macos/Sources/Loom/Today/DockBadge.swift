import AppKit

/// The Dock icon's badge: the same count as Today's headline and the sidebar, nothing at zero.
enum DockBadge {
    @MainActor static func show(_ count: Int) {
        let label = count > 0 ? String(count) : nil
        if NSApp.dockTile.badgeLabel != label { NSApp.dockTile.badgeLabel = label }
    }
}
