// Visual building blocks and display settings adapted from OpenBoard's Theme.swift and Settings.swift (MIT).
// See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

enum SettingKey {
    static let appearance = "appearance"
    static let accent = "accent"
    static let density = "cardDensity"
    static let showID = "showTaskID"
    static let showStage = "showStage"
    static let showAssignee = "showAssignee"
    static let showLabels = "showLabels"
    static let showModule = "showModule"
    static let showPR = "showPR"
    static let workLayout = "workLayout"
    static let lastSpace = "lastSpace"
    /// Building plus In review per person before Today warns (4).
    static let flightLimit = "flightLimit"
    /// Days merged work may wait for a release before Today nudges (2).
    static let shipDays = "shipDays"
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

enum AccentChoice: String, CaseIterable, Identifiable {
    case system, indigo, blue, purple, pink, red, orange, green, teal, graphite

    var id: Self { self }
    var title: String { rawValue.capitalized }

    /// `nil` follows the accent color chosen in System Settings.
    var color: Color? {
        switch self {
        case .system: nil
        case .indigo: .indigo
        case .blue: .blue
        case .purple: .purple
        case .pink: .pink
        case .red: .red
        case .orange: .orange
        case .green: .green
        case .teal: .teal
        case .graphite: .gray
        }
    }
}

enum CardDensity: String, CaseIterable, Identifiable {
    case comfortable, compact

    var id: Self { self }
    var title: String { rawValue.capitalized }
    var padding: CGFloat { self == .compact ? 8 : 12 }
    var spacing: CGFloat { self == .compact ? 6 : 8 }
}

enum WorkLayout: String, CaseIterable, Identifiable {
    case kanban, list

    var id: Self { self }
    var title: String { self == .kanban ? "Board" : "List" }
    var symbol: String { self == .kanban ? "rectangle.split.3x1" : "list.bullet" }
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

/// A native segmented control over a few choices.
struct Segments<Value: Hashable>: View {
    @Binding var selection: Value
    let options: [(value: Value, title: String)]

    var body: some View {
        Picker("View", selection: $selection) {
            ForEach(options, id: \.value) { option in Text(option.title).tag(option.value) }
        }
        .labelsHidden()
        .pickerStyle(.segmented)
        .fixedSize()
    }
}

struct ProgressBar: View {
    let fraction: Double
    var tint: Color = .accentColor

    var body: some View {
        GeometryReader { geometry in
            ZStack(alignment: .leading) {
                Capsule().fill(.quaternary.opacity(0.7))
                Capsule()
                    .fill(tint)
                    .frame(width: max(geometry.size.width * min(max(fraction, 0), 1), fraction > 0 ? 6 : 0))
            }
        }
        .frame(height: 6)
        .accessibilityValue("\(Int(fraction * 100)) percent")
    }
}

/// Lays children out in rows, wrapping when a row is full.
struct FlowLayout: Layout {
    var spacing: CGFloat = 4

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = rows(for: subviews, width: proposal.width ?? .infinity)
        let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0))
        return CGSize(width: rows.map(\.width).max() ?? 0, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in rows(for: subviews, width: bounds.width) {
            var x = bounds.minX
            for item in row.items {
                subviews[item.index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(item.size))
                x += item.size.width + spacing
            }
            y += row.height + spacing
        }
    }

    private struct Row {
        var items: [(index: Int, size: CGSize)] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    private func rows(for subviews: Subviews, width: CGFloat) -> [Row] {
        var rows = [Row()]
        for index in subviews.indices {
            let ideal = subviews[index].sizeThatFits(.unspecified)
            let size = ideal.width > width ? subviews[index].sizeThatFits(ProposedViewSize(width: width, height: nil)) : ideal
            if rows[rows.count - 1].width + spacing + size.width > width && !rows[rows.count - 1].items.isEmpty {
                rows.append(Row())
            }
            var row = rows[rows.count - 1]
            row.width = row.items.isEmpty ? size.width : row.width + spacing + size.width
            row.height = max(row.height, size.height)
            row.items.append((index, size))
            rows[rows.count - 1] = row
        }
        return rows
    }
}
