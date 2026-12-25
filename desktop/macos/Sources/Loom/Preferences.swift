import AppKit
import SwiftUI

/// What the app remembers between launches, each under the name it is stored by.
enum Preference: String {
    case appearance, accent, workLayout, workGrouping, lastSpace, sidebarShown, sidebarWidth, panelWidth, workLookedAt
    case avatarColors, roomChannelsOpen, insightsDays, settingsPane
    /// Room's conversation dock beside the town, and its pinned conversation list.
    case roomDockShown, roomListPinned
    /// The owner's id and name as loom last said them, for a window that can't read loom yet.
    case ownerID, ownerName
    /// The asks already notified, the kinds switched off, the asks in the last summary, and the Dock and menu bar.
    case alertsSeen, alertsOff, alertsMore, dockBadge, menuBarShown
}

extension UserDefaults {
    func set(_ value: Any?, for preference: Preference) { set(value, forKey: preference.rawValue) }
    func object(for preference: Preference) -> Any? { object(forKey: preference.rawValue) }

    /// A stored option, or `fallback` when none is stored or the stored one no longer exists.
    func option<Option: RawRepresentable<String>>(_ preference: Preference, or fallback: Option) -> Option {
        string(forKey: preference.rawValue).flatMap { Option(rawValue: $0) } ?? fallback
    }
}

/// Light, dark, or whichever macOS shows.
enum Appearance: String, CaseIterable, Identifiable {
    case system, light, dark

    var id: Self { self }
    var title: String { self == .system ? "Auto" : rawValue.capitalized }

    /// The look AppKit draws in; none follows macOS.
    var look: NSAppearance? {
        switch self {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

/// The Mac's own accent colours, in the order System Settings lists them.
enum Accent: String, CaseIterable, Identifiable {
    case system, blue, purple, pink, red, orange, yellow, green, graphite

    var id: Self { self }
    var title: String { self == .system ? "Same as macOS" : rawValue.capitalized }

    /// None follows the accent chosen in System Settings.
    var color: Color? {
        switch self {
        case .system: nil
        case .blue: .blue
        case .purple: .purple
        case .pink: .pink
        case .red: .red
        case .orange: .orange
        case .yellow: .yellow
        case .green: .green
        case .graphite: .gray
        }
    }
}

/// The Work page as rows or as lanes.
enum WorkLayout: String, CaseIterable, Identifiable {
    case list, board

    var id: Self { self }
    var title: String { rawValue.capitalized }
}

/// The owner's accent and appearance on a window's content.
struct ChosenLook: ViewModifier {
    @AppStorage(Preference.accent.rawValue) private var accent = Accent.system
    @AppStorage(Preference.appearance.rawValue) private var appearance = Appearance.system

    func body(content: Content) -> some View {
        content
            .tint(accent.color)
            .onChange(of: appearance, initial: true) { NSApp.appearance = appearance.look }
    }
}
