// Display settings adapted from OpenBoard's Theme.swift and Settings.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

enum SettingKey {
    static let appearance = "appearance"
    static let accent = "accent"
    static let workLayout = "workLayout"
    static let workGrouping = "workGrouping"
    static let lastSpace = "lastSpace"
    static let sidebarShown = "sidebarShown"
    static let sidebarWidth = "sidebarWidth"
    static let panelWidth = "panelWidth"
    static let workLookedAt = "workLookedAt"
    static let avatarColors = "avatarColors"
}

extension UserDefaults {
    func choice<Value: RawRepresentable>(_ key: String, default fallback: Value) -> Value where Value.RawValue == String {
        guard let raw = string(forKey: key) else { return fallback }
        return Value(rawValue: raw) ?? fallback
    }
}

enum AppAppearance: String, CaseIterable, Identifiable {
    case system, light, dark

    var id: Self { self }
    var title: String { rawValue.capitalized }

    var nsAppearance: NSAppearance? {
        switch self {
        case .system: nil
        case .light: NSAppearance(named: .aqua)
        case .dark: NSAppearance(named: .darkAqua)
        }
    }
}

/// The Mac's own accent set, in its order: Multicolor follows the one chosen in System Settings.
enum AccentChoice: String, CaseIterable, Identifiable {
    case system, blue, purple, pink, red, orange, yellow, green, graphite

    var id: Self { self }
    var title: String { self == .system ? "Multicolor" : rawValue.capitalized }

    /// `nil` follows the accent color chosen in System Settings.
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

enum WorkLayout: String, CaseIterable, Identifiable {
    case list, board

    var id: Self { self }
    var title: String { self == .board ? "Board" : "List" }
}

/// Applies the chosen accent and light or dark mode to a window's content.
struct Themed: ViewModifier {
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .system
    @AppStorage(SettingKey.appearance) private var appearance: AppAppearance = .system

    func body(content: Content) -> some View {
        content
            .tint(accent.color)
            .onChange(of: appearance, initial: true) { _, value in NSApp.appearance = value.nsAppearance }
    }
}
