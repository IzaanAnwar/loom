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

/// Board cards drawn solid, or as Liquid Glass over the lane.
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

/// The themed frame around the page: the page sits on a rounded card and the space's theme shows around it.
enum PageFrame {
    static let defaultWidth = 8.0
    static let defaultCornerRadius = 10.0
    static let widths = 2.0...16.0
    static let cornerRadii = 0.0...20.0
}

/// Applies the chosen accent and light or dark mode to a window's content.
struct Themed: ViewModifier {
    @AppStorage(SettingKey.accent) private var accent: AccentChoice = .blue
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
    /// Liquid Glass on macOS 26 and later; the regular material before.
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

    /// A glass capsule button on macOS 26 and later, bordered before. Prominent is a view's main action.
    @ViewBuilder
    func glassButton(prominent: Bool = false, circle: Bool = false) -> some View {
        if #available(macOS 26, *) {
            buttonStyle(GlassCapsuleButtonStyle(prominent: prominent, isCircle: circle))
        } else if prominent {
            buttonStyle(.borderedProminent)
        } else {
            buttonStyle(.bordered)
        }
    }

    /// A menu shown as a glass button, like `glassButton()`.
    func glassMenu(prominent: Bool = false, circle: Bool = false) -> some View {
        menuStyle(.button)
            .buttonStyle(GlassCapsuleButtonStyle(prominent: prominent, isCircle: circle))
            .menuIndicator(.hidden)
            .fixedSize()
    }
}

/// A label on a capsule of glass, sized by the control size. Icon-only labels come out round.
struct GlassCapsule<Label: View>: View {
    var prominent = false
    var isPressed = false
    var isCircle = false
    @ViewBuilder let label: () -> Label
    @Environment(\.controlSize) private var controlSize
    @Environment(\.isEnabled) private var isEnabled

    private var height: CGFloat {
        switch controlSize {
        case .mini, .small: 24
        case .large, .extraLarge: 34
        default: 28
        }
    }

    var body: some View {
        label()
            .font((controlSize == .large || controlSize == .extraLarge ? Font.body : .callout).weight(prominent ? .semibold : .medium))
            .lineLimit(1)
            .foregroundStyle(Color.primary)
            .padding(.horizontal, isCircle ? 0 : height * 0.42)
            .frame(minWidth: height, minHeight: height)
            .frame(width: isCircle ? height : nil, height: isCircle ? height : nil)
            .contentShape(Capsule())
            .liquidGlass(in: Capsule(), interactive: true)
            .opacity(isEnabled ? 1 : 0.45)
            .scaleEffect(isPressed ? 0.97 : 1)
    }
}

struct GlassCapsuleButtonStyle: ButtonStyle {
    var prominent = false
    var isCircle = false

    func makeBody(configuration: Configuration) -> some View {
        GlassCapsule(prominent: prominent, isPressed: configuration.isPressed, isCircle: isCircle) { configuration.label }
            .animation(.snappy(duration: 0.15), value: configuration.isPressed)
    }
}

/// A row of choices on a glass capsule, the chosen one on an accent thumb that slides between them.
struct GlassTabs<Value: Hashable>: View {
    @Binding var selection: Value
    let options: [(value: Value, title: String)]
    @Namespace private var thumb

    var body: some View {
        HStack(spacing: 0) {
            ForEach(options, id: \.value) { option in
                let isSelected = option.value == selection
                Button {
                    withAnimation(.snappy(duration: 0.25)) { selection = option.value }
                } label: {
                    Text(option.title)
                        .font(.callout.weight(.medium))
                        .foregroundStyle(isSelected ? Color.white : Color.primary)
                        .frame(maxWidth: .infinity)
                        .frame(height: 22)
                        .background {
                            if isSelected {
                                Capsule().fill(Color.accentColor).matchedGeometryEffect(id: "thumb", in: thumb)
                            }
                        }
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .focusEffectDisabled()
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(2)
        .liquidGlass(in: Capsule(), interactive: true)
    }
}

/// A rounded glass group, like the sidebar's controls.
struct GlassGroup<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .frame(maxWidth: .infinity, alignment: .leading)
            .liquidGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// A titled section on glass (Overview, Modules and Labels).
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
        .liquidGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous))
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
        .liquidGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous))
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
            .background(RoundedRectangle(cornerRadius: 5, style: .continuous).fill(.background.opacity(0.6)))
            .overlay(RoundedRectangle(cornerRadius: 5, style: .continuous).strokeBorder(.separator))
    }
}

struct LabelChip: View {
    let label: String

    var body: some View {
        Chip {
            Circle().fill(Palette.color(named: label)).frame(width: 7, height: 7)
            Text(label).lineLimit(1).foregroundStyle(.secondary)
        }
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
                    .fill(tint.gradient)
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
