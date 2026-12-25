import AppKit

/// loom's windows as the owner sees them.
enum LoomWindows {
    /// What decides whether one window counts as seen.
    struct Facts: Equatable {
        var normalLevel: Bool
        var visible: Bool
        var key: Bool
        var uncovered: Bool
        var minimised: Bool

        init(normalLevel: Bool, visible: Bool, key: Bool, uncovered: Bool, minimised: Bool = false) {
            self.normalLevel = normalLevel
            self.visible = visible
            self.key = key
            self.uncovered = uncovered
            self.minimised = minimised
        }

        init(_ window: NSWindow) {
            self.init(normalLevel: window.level == .normal, visible: window.isVisible, key: window.isKeyWindow,
                      uncovered: window.occlusionState.contains(.visible), minimised: window.isMiniaturized)
        }
    }

    /// A window counts when it is on screen and either takes the keyboard, as the open menu bar panel does, or is a
    /// normal window not covered: the main window, an item's or Settings. The menu bar item never takes the keyboard
    /// and sits above the normal level, so it never counts.
    static func counts(_ window: Facts) -> Bool {
        guard window.visible, window.uncovered, !window.minimised else { return false }
        return window.key || window.normalLevel
    }

    static func seen() -> Bool {
        NSApplication.shared.windows.contains { counts(Facts($0)) }
    }
}
