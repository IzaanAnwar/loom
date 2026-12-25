import AppKit

/// loom's windows as the owner sees them.
enum LoomWindows {
    /// A loom window on screen and not covered: the main window, an item's or Settings. The menu bar's mark and
    /// panel sit at other levels and don't count, so a closed window lets loom ask less often.
    static func seen() -> Bool {
        NSApplication.shared.windows.contains { $0.isVisible && $0.level == .normal && $0.occlusionState.contains(.visible) }
    }
}
