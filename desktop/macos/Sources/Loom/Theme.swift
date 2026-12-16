// Visual building blocks and display settings adapted from OpenBoard's Theme.swift and Settings.swift (MIT).
// See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

enum SettingKey {
    static let appearance = "appearance"
    static let accent = "accent"
    static let density = "cardDensity"
    static let cardStyle = "cardStyle"
    static let showID = "showTaskID"
    static let showStage = "showStage"
    static let showAssignee = "showAssignee"
    static let showLabels = "showLabels"
    static let showModule = "showModule"
    static let showPR = "showPR"
    static let workLayout = "workLayout"
    static let themeTint = "themeTint"
    static let pageFrame = "pageFrame"
    static let pageFrameWidth = "pageFrameWidth"
    static let pageCornerRadius = "pageCornerRadius"
    static let sidebarWidth = "sidebarWidth"
    static let sidebarAutoHides = "sidebarAutoHides"
    static let spaceStyles = "spaceStyles"
    static let lastSpace = "lastSpace"
    /// The item panel's width, 360 to 480.
    static let panelWidth = "itemPanelWidth"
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

/// Board cards drawn solid (the default), or as Liquid Glass over the lane (Settings, Advanced).
enum CardStyle: String, CaseIterable, Identifiable {
    case solid, glass

    var id: Self { self }
    var title: String { self == .glass ? "Liquid Glass" : "Solid" }
}

enum WorkLayout: String, CaseIterable, Identifiable {
    case kanban, list

    var id: Self { self }
    var title: String { self == .kanban ? "Board" : "List" }
    var symbol: String { self == .kanban ? "rectangle.split.3x1" : "list.bullet" }
}

/// Where the space theme tints the window.
enum ThemeTint: String, CaseIterable, Identifiable {
    case window, sidebar, off

    var id: Self { self }

    var title: String {
        switch self {
        case .window: "Sidebar and window"
        case .sidebar: "Sidebar only"
        case .off: "Off"
        }
    }
}

/// The themed frame around the page (Settings, Advanced; off by default): the page sits on a rounded card and the
/// space's theme shows around it.
enum PageFrame {
    static let defaultWidth = 8.0
    static let defaultCornerRadius = 10.0
    static let widths = 2.0...16.0
    static let cornerRadii = 0.0...20.0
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

/// Color tokens: spaces and labels pick theirs from their name, so a label keeps its color on every laptop.
enum Palette {
    static let tokens = ["indigo", "blue", "teal", "green", "yellow", "orange", "red", "pink", "purple", "gray"]

    static func color(_ token: String) -> Color {
        switch token {
        case "indigo": .indigo
        case "blue": .blue
        case "teal": .teal
        case "green": .green
        case "yellow": .yellow
        case "orange": .orange
        case "red": .red
        case "pink": .pink
        case "purple": .purple
        default: .gray
        }
    }

    /// A stable color for a name (FNV-1a, so it is the same on every run and machine).
    static func color(named name: String) -> Color {
        var hash: UInt32 = 2_166_136_261
        for byte in name.lowercased().utf8 {
            hash = (hash ^ UInt32(byte)) &* 16_777_619
        }
        return color(tokens[Int(hash % UInt32(tokens.count - 1))])
    }
}

extension View {
    /// Liquid Glass on macOS 26 and later, the regular material before: only for the control layer (the search
    /// palette), never for content.
    @ViewBuilder
    func liquidGlass(in shape: some Shape, interactive: Bool = false, tint: Color? = nil) -> some View {
        #if compiler(>=6.2)
        if #available(macOS 26, *) {
            glassEffect(Glass.regular.tint(tint).interactive(interactive), in: shape)
        } else {
            background(.regularMaterial, in: shape)
        }
        #else
        background(.regularMaterial, in: shape)
        #endif
    }

    /// A button in the app's style: the view's one filled action when prominent, else a quiet one. An icon-only
    /// label comes out as a square icon button.
    func loomButton(prominent: Bool = false, circle: Bool = false) -> some View {
        buttonStyle(LoomButtonStyle(kind: prominent ? .primary : .secondary, small: circle))
    }

    /// A menu drawn as a quiet button.
    func loomMenu(prominent: Bool = false, circle: Bool = false) -> some View {
        menuStyle(.button)
            .buttonStyle(LoomButtonStyle(kind: prominent ? .primary : .secondary, small: true))
            .menuIndicator(circle ? .hidden : .visible)
            .fixedSize()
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

/// A rounded group on solid colour.
struct ContentGroup<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .frame(maxWidth: .infinity, alignment: .leading)
            .surface(Radius.group)
    }
}

/// A titled section on a solid group.
struct Card<Content: View>: View {
    let title: String
    let symbol: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label(title, systemImage: symbol).font(.headline)
            content
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(16)
        .surface(Radius.group)
    }
}

struct StatTile: View {
    let title: String
    let value: Int
    let symbol: String
    let tint: Color

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: symbol)
                .font(.caption.weight(.medium))
                .foregroundStyle(tint)
            Text("\(value)").font(.system(size: 26, weight: .semibold).monospacedDigit())
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .surface(Radius.group)
    }
}

/// A small bordered pill, the building block of card properties.
struct Chip<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        HStack(spacing: 4) { content }
            .font(.system(size: 11, weight: .medium))
            .padding(.horizontal, 6)
            .frame(height: 20)
            .foregroundStyle(Ink.secondary)
            .background(RoundedRectangle(cornerRadius: Radius.chip, style: .continuous).fill(Ink.grouped))
            .overlay(RoundedRectangle(cornerRadius: Radius.chip, style: .continuous).strokeBorder(Ink.line))
    }
}

/// A label as a neutral chip: labels get no colour, so red keeps meaning failed.
struct LabelChip: View {
    let label: String

    var body: some View {
        ToneChip(label)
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

/// Done and total counts for a set of items.
struct DoneCount {
    let done: Int
    let total: Int

    init(_ items: [BoardItem]) {
        done = items.filter(\.isDone).count
        total = items.count
    }

    var fraction: Double { total == 0 ? 0 : Double(done) / Double(total) }
    var percent: String { "\(Int((fraction * 100).rounded()))%" }
}

extension Comparable {
    func clamped(to range: ClosedRange<Self>) -> Self {
        min(max(self, range.lowerBound), range.upperBound)
    }
}
