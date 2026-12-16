// CER-850: the one look every page draws with. Neutral surfaces, the system accent, and one colour (orange) that
// only ever means "needs you". Values come from the approved mockup's token sheet; each text pair measures 4.5:1
// or better in both modes.
import AppKit
import SwiftUI

extension Color {
    /// A colour with one value for light mode and one for dark, resolved by AppKit as the appearance changes.
    init(light: UInt32, dark: UInt32, lightAlpha: Double = 1, darkAlpha: Double = 1) {
        self.init(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.aqua, .darkAqua]) == .darkAqua
            let hex = isDark ? dark : light
            return NSColor(
                srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
                green: CGFloat((hex >> 8) & 0xFF) / 255,
                blue: CGFloat(hex & 0xFF) / 255,
                alpha: isDark ? darkAlpha : lightAlpha
            )
        })
    }
}

/// Colour roles. Components use these, never a raw value.
enum Ink {
    static let window = Color(light: 0xFFFFFF, dark: 0x1E1E20)
    static let grouped = Color(light: 0xF5F5F7, dark: 0x242427)
    static let card = Color(light: 0xFFFFFF, dark: 0x2A2A2D)
    static let fill = Color(light: 0xEBEBEF, dark: 0x35353A)
    static let label = Color(light: 0x1D1D1F, dark: 0xF2F2F5)
    static let secondary = Color(light: 0x4F4F55, dark: 0xC9C9CF)
    static let tertiary = Color(light: 0x6E6E73, dark: 0xA1A1A7)
    static let line = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.08, darkAlpha: 0.08)
    static let strongLine = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.14, darkAlpha: 0.15)
    static let trackOff = Color(light: 0xE1E1E6, dark: 0x46464C)

    /// The system accent: one primary button per view, links, the current stage step.
    static let accent = Color.accentColor
    static let accentFill = Color.accentColor.opacity(0.12)

    /// Needs you, and only that: asks, gates and quiet sessions.
    static let ask = Color(light: 0xB45309, dark: 0xFFB35C)
    static let askFill = Color(light: 0xFFF5E8, dark: 0xFF9F0A, darkAlpha: 0.10)
    static let askLine = Color(light: 0xF3D6AC, dark: 0xFF9F0A, darkAlpha: 0.30)
    /// The sidebar badge: dark text on it measures 8.8:1.
    static let badge = Color(light: 0xFF9F0A, dark: 0xFF9F0A)
    static let onBadge = Color(light: 0x241300, dark: 0x241300)

    static let ok = Color(light: 0x1A7F37, dark: 0x5FD68A)
    static let okFill = Color(light: 0xE8F5EC, dark: 0x5FD68A, darkAlpha: 0.12)
    /// Failed, and nothing else.
    static let bad = Color(light: 0xC62828, dark: 0xFF7B7B)
    static let badFill = Color(light: 0xFDEDED, dark: 0xFF7B7B, darkAlpha: 0.12)
    static let merged = Color(light: 0x6F3CC4, dark: 0xC0A0FF)
    static let mergedFill = Color(light: 0xF2ECFB, dark: 0xC0A0FF, darkAlpha: 0.14)

    static let live = Color(light: 0x30B158, dark: 0x30B158)
    static let quiet = Color(light: 0xE8890C, dark: 0xE8890C)
    static let waiting = Color(light: 0xE8710A, dark: 0xE8710A)
}

/// The type scale: SF Pro at the mockup's sizes. Nothing below 11 pt.
enum TextStyle {
    static let largeTitle = Font.system(size: 26, weight: .bold)
    static let display = Font.system(size: 22, weight: .bold)
    static let title = Font.system(size: 15, weight: .semibold)
    static let headline = Font.system(size: 13, weight: .semibold)
    static let body = Font.system(size: 13)
    static let callout = Font.system(size: 12)
    static let caption = Font.system(size: 11, weight: .medium)
    static let mono = Font.system(size: 11, weight: .medium, design: .monospaced)
}

enum Gap {
    static let xs: CGFloat = 4
    static let s: CGFloat = 8
    static let m: CGFloat = 12
    static let l: CGFloat = 16
    static let xl: CGFloat = 20
    static let xxl: CGFloat = 24
    static let page: CGFloat = 32
}

enum Radius {
    static let chip: CGFloat = 5
    static let control: CGFloat = 7
    static let card: CGFloat = 10
    static let group: CGFloat = 12
}

extension View {
    func largeTitleStyle() -> some View { font(TextStyle.largeTitle).tracking(-0.39) }
    func displayStyle() -> some View { font(TextStyle.display).tracking(-0.22) }

    /// A card or group on solid colour, with a hairline and a soft shadow; Increase Contrast draws a stronger edge.
    func surface(_ radius: CGFloat = Radius.card, fill: Color = Ink.card) -> some View {
        modifier(Surface(radius: radius, fill: fill))
    }
}

private struct Surface: ViewModifier {
    let radius: CGFloat
    let fill: Color
    @Environment(\.colorSchemeContrast) private var contrast

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        content
            .background(shape.fill(fill).shadow(color: .black.opacity(0.05), radius: 1, y: 1))
            .overlay(shape.strokeBorder(contrast == .increased ? Ink.strongLine : Ink.line, lineWidth: 1))
    }
}

/// What a chip says with its colour; every colour also comes with a word.
enum Tone {
    case neutral, ok, bad, ask, merged, accent

    var foreground: Color {
        switch self {
        case .neutral: Ink.secondary
        case .ok: Ink.ok
        case .bad: Ink.bad
        case .ask: Ink.ask
        case .merged: Ink.merged
        case .accent: Ink.accent
        }
    }

    var fill: Color {
        switch self {
        case .neutral: Ink.grouped
        case .ok: Ink.okFill
        case .bad: Ink.badFill
        case .ask: Ink.askFill
        case .merged: Ink.mergedFill
        case .accent: Ink.accentFill
        }
    }
}

/// A small label: a fact (CI passed), a state (Waits on you) or a neutral tag.
struct ToneChip: View {
    let text: String
    var tone: Tone = .neutral
    var symbol: String?

    init(_ text: String, tone: Tone = .neutral, symbol: String? = nil) {
        self.text = text
        self.tone = tone
        self.symbol = symbol
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.chip, style: .continuous)
        HStack(spacing: 4) {
            if let symbol { Image(systemName: symbol).font(.system(size: 9, weight: .semibold)) }
            Text(text).lineLimit(1)
        }
        .font(TextStyle.caption)
        .foregroundStyle(tone.foreground)
        .padding(.horizontal, 6)
        .frame(height: 20)
        .background(shape.fill(tone.fill))
        .overlay {
            if tone == .neutral || tone == .ask {
                shape.strokeBorder(tone == .ask ? Ink.askLine : Ink.line, lineWidth: 1)
            }
        }
        .fixedSize()
    }
}

/// The seven stages work goes through, filled from facts. Done steps are grey, the current one is the accent, a
/// shipped item is all green. It never takes a drag.
struct StageTrack: View {
    static let stages = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod"]
    static let names = ["Planned", "Building", "In PR", "Merged", "On QA", "Verified", "In prod"]

    let stage: String
    var width: CGFloat = 84
    var isLarge = false

    static func name(_ stage: String) -> String {
        stages.firstIndex(of: stage).map { names[$0] } ?? stage.words.capitalized
    }

    var body: some View {
        let index = Self.stages.firstIndex(of: stage)
        let shipped = stage == "in_prod"
        HStack(spacing: isLarge ? 3 : 2) {
            ForEach(0..<Self.stages.count, id: \.self) { step in
                Capsule()
                    .fill(color(step: step, current: index, shipped: shipped))
                    .frame(height: isLarge ? 6 : 4)
            }
        }
        .frame(width: isLarge ? nil : width)
        .accessibilityElement()
        .accessibilityLabel(index.map { "Stage \($0 + 1) of 7: \(Self.names[$0])" } ?? "Stage: \(stage.words)")
    }

    private func color(step: Int, current: Int?, shipped: Bool) -> Color {
        if shipped { return Ink.ok }
        guard let current else { return Ink.trackOff }
        if step < current { return Ink.tertiary }
        if step == current { return Ink.accent }
        return Ink.trackOff
    }
}

/// A session's health: working (green), quiet for a while (amber), waiting on you (orange), or gone (a ring).
struct HealthDot: View {
    enum Health { case working, quiet, waits, off }
    let state: Health
    var size: CGFloat = 7

    init(_ state: Health, size: CGFloat = 7) {
        self.state = state
        self.size = size
    }

    init(word: String?) {
        switch word {
        case "working", "live": state = .working
        case "quiet", "idle": state = .quiet
        case "waits": state = .waits
        default: state = .off
        }
    }

    var body: some View {
        Group {
            switch state {
            case .working:
                Circle().fill(Ink.live).overlay(Circle().stroke(Ink.live.opacity(0.18), lineWidth: 3).padding(-1.5))
            case .quiet: Circle().fill(Ink.quiet)
            case .waits: Circle().fill(Ink.waiting)
            case .off: Circle().strokeBorder(Ink.tertiary, lineWidth: 1.5)
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// A person's initial on a muted colour of their own.
struct Avatar: View {
    let name: String
    var size: CGFloat = 20

    private static let colors: [Color] = [
        Color(light: 0x8A6BD1, dark: 0x8A6BD1), Color(light: 0x2F8F83, dark: 0x2F8F83), Color(light: 0xC0673A, dark: 0xC0673A),
        Color(light: 0x5A6270, dark: 0x5A6270), Color(light: 0x3D7BC4, dark: 0x3D7BC4), Color(light: 0xA4506B, dark: 0xA4506B),
    ]

    var body: some View {
        let letter = name.trimmingCharacters(in: .whitespaces).first.map { String($0).uppercased() } ?? "–"
        Text(letter)
            .font(.system(size: size * 0.5, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(Self.color(for: name)))
            .help(name)
            .accessibilityLabel(name)
    }

    static func color(for name: String) -> Color {
        var hash: UInt32 = 2_166_136_261
        for byte in name.lowercased().utf8 { hash = (hash ^ UInt32(byte)) &* 16_777_619 }
        return colors[Int(hash % UInt32(colors.count))]
    }
}

/// An icon-only button: always a tooltip, and the tooltip's words as its accessible name.
struct IconButton: View {
    let symbol: String
    let help: String
    var size: CGFloat = 28
    let action: () -> Void
    @State private var isHovered = false

    init(_ symbol: String, help: String, size: CGFloat = 28, action: @escaping () -> Void) {
        self.symbol = symbol
        self.help = help
        self.size = size
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: size > 24 ? 13 : 12, weight: .medium))
                .foregroundStyle(Ink.secondary)
                .frame(width: size, height: size)
                .background(RoundedRectangle(cornerRadius: size > 24 ? Radius.control : 6, style: .continuous)
                    .fill(isHovered ? Ink.fill : .clear))
                .contentShape(Rectangle())
        }
        .buttonStyle(PressStyle())
        .onHover { isHovered = $0 }
        .help(help)
        .accessibilityLabel(help.components(separatedBy: " (").first ?? help)
    }
}

/// Copies text, then shows a check for a moment. Icon-only, with a tooltip.
struct CopyButton: View {
    let text: () -> String
    let help: String
    var size: CGFloat = 24
    var symbol = "doc.on.doc"
    @State private var copied = false

    init(help: String, size: CGFloat = 24, symbol: String = "doc.on.doc", text: @escaping () -> String) {
        self.help = help
        self.size = size
        self.symbol = symbol
        self.text = text
    }

    var body: some View {
        IconButton(copied ? "checkmark" : symbol, help: copied ? "Copied" : help, size: size) {
            NSPasteboard.general.clearContents()
            NSPasteboard.general.setString(text(), forType: .string)
            copied = true
            Task {
                try? await Task.sleep(for: .seconds(1.4))
                copied = false
            }
        }
        .contentTransition(.symbolEffect(.replace))
    }
}

/// Presses to 0.97: every pressable thing answers the press at once.
struct PressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

/// The view's one filled button, a quiet secondary one, or a plain accent-text one.
struct LoomButtonStyle: ButtonStyle {
    enum Kind { case primary, secondary, plain }
    var kind: Kind = .secondary
    var small = false
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: small ? 6 : Radius.control, style: .continuous)
        configuration.label
            .font(.system(size: small ? 12 : 13, weight: .medium))
            .lineLimit(1)
            .foregroundStyle(kind == .primary ? Color.white : kind == .plain ? Ink.accent : Ink.label)
            .padding(.horizontal, kind == .plain ? 6 : small ? 9 : 12)
            .frame(height: small ? 24 : 28)
            .background {
                switch kind {
                case .primary: shape.fill(Ink.accent)
                case .secondary: shape.fill(Ink.fill).overlay(shape.strokeBorder(Ink.strongLine, lineWidth: 0.5))
                case .plain: Color.clear
                }
            }
            .contentShape(shape)
            .opacity(isEnabled ? (configuration.isPressed ? 0.85 : 1) : 0.45)
            .scaleEffect(configuration.isPressed ? 0.97 : 1)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

extension ButtonStyle where Self == LoomButtonStyle {
    static var loomPrimary: LoomButtonStyle { LoomButtonStyle(kind: .primary) }
    static var loomSecondary: LoomButtonStyle { LoomButtonStyle(kind: .secondary) }
    static var loomPlain: LoomButtonStyle { LoomButtonStyle(kind: .plain) }
    static func loom(_ kind: LoomButtonStyle.Kind, small: Bool = false) -> LoomButtonStyle {
        LoomButtonStyle(kind: kind, small: small)
    }
}

/// A rounded pill with a ring: a filter or a quiet toggle in a toolbar.
struct PillLabel: View {
    let title: String
    var symbol: String?
    var isOn = false

    var body: some View {
        HStack(spacing: 6) {
            Text(title).lineLimit(1)
            if let symbol { Image(systemName: symbol).font(.system(size: 9, weight: .semibold)) }
        }
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(isOn ? Ink.accent : Ink.secondary)
        .padding(.horizontal, 10)
        .frame(height: 26)
        .background(Capsule().fill(isOn ? Ink.accentFill : .clear))
        .overlay(Capsule().strokeBorder(isOn ? Ink.accent.opacity(0.4) : Ink.strongLine, lineWidth: 1))
        .contentShape(Capsule())
    }
}

/// A section's title with its count, and an optional note on the right.
struct SectionHead<Trailing: View>: View {
    let title: String
    var count: Int?
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(title).font(TextStyle.title).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            if let count { Text("\(count)").font(.system(size: 13, weight: .medium)).monospacedDigit().foregroundStyle(Ink.tertiary) }
            Spacer(minLength: 8)
            trailing()
        }
    }
}

extension SectionHead where Trailing == EmptyView {
    init(title: String, count: Int? = nil) {
        self.init(title: title, count: count) { EmptyView() }
    }
}

/// A small heading inside a group: "Building 3".
struct MiniHead: View {
    let title: String
    var count: Int?

    var body: some View {
        HStack(spacing: 6) {
            Text(title)
            if let count { Text("\(count)").fontWeight(.medium).foregroundStyle(Ink.tertiary).monospacedDigit() }
        }
        .font(.system(size: 12, weight: .semibold))
        .foregroundStyle(Ink.secondary)
        .padding(.horizontal, 10)
        .padding(.top, 12)
        .padding(.bottom, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityAddTraits(.isHeader)
    }
}

/// A notice on the needs-you colour: the cause, and what clears it.
struct Banner<Actions: View>: View {
    let title: String
    let detail: String?
    var symbol = "exclamationmark.triangle"
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.card, style: .continuous)
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.ask).padding(.top, 1)
            VStack(alignment: .leading, spacing: 6) {
                Text(title).font(TextStyle.headline).foregroundStyle(Ink.label)
                if let detail { Text(detail).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true) }
                actions()
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(shape.fill(Ink.askFill))
        .overlay(shape.strokeBorder(Ink.askLine, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }
}

extension Banner where Actions == EmptyView {
    init(title: String, detail: String?, symbol: String = "exclamationmark.triangle") {
        self.init(title: title, detail: detail, symbol: symbol) { EmptyView() }
    }
}

/// A row in a list group: a hairline between rows, hover fill, and the whole row presses.
struct ListRow<Content: View>: View {
    var isSelected = false
    let action: (() -> Void)?
    @ViewBuilder var content: () -> Content
    @State private var isHovered = false

    init(isSelected: Bool = false, action: (() -> Void)? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.isSelected = isSelected
        self.action = action
        self.content = content
    }

    var body: some View {
        let row = HStack(spacing: 10) { content() }
            .font(TextStyle.body)
            .padding(.horizontal, 10)
            .frame(minHeight: 34)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous)
                .fill(isSelected ? Ink.accentFill : isHovered && action != nil ? Ink.grouped : .clear))
            .contentShape(Rectangle())
            .onHover { isHovered = $0 }
        if let action {
            Button(action: action) { row }.buttonStyle(.plain)
        } else {
            row
        }
    }
}

/// The page's toolbar strip: its title, a quiet subtitle, then the page's controls. Empty parts drag the window.
struct PageToolbar<Controls: View>: View {
    let model: TodayModel
    let title: String
    var subtitle: String?
    @ViewBuilder var controls: () -> Controls

    var body: some View {
        HStack(spacing: 10) {
            if !model.shell.isSidebarVisible {
                Color.clear.frame(width: Sidebar.trafficLightsWidth - 20)
                SidebarToggle(model: model)
            }
            Text(title).font(TextStyle.title).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            if let subtitle { Text(subtitle).font(TextStyle.body).foregroundStyle(Ink.tertiary).lineLimit(1) }
            controls()
            OpenedByPill(model: model)
        }
        .padding(.horizontal, Gap.xl)
        .frame(minHeight: 52)
        .contentShape(Rectangle())
        .gesture(WindowDragGesture())
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
    }
}
