// The look every page draws with: neutral surfaces, the system accent, and orange that only ever means "needs you".
// Text measures 4.5:1 or better on its surface in both modes.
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

/// Colour roles, from the preview the owner approved. Components use these, never a raw value. Text measures 4.5:1 or
/// better on the surface it sits on; marks 3:1.
enum Ink {
    /// The page.
    static let window = Color(light: 0xFFFFFF, dark: 0x171718)
    /// The sidebar: opaque, one step off the page.
    static let side = Color(light: 0xF3F3F4, dark: 0x202022)
    /// Raised surfaces: an open ask, a card, the palette.
    static let card = Color(light: 0xFFFFFF, dark: 0x29292C)
    /// Quiet fills: a secondary button, a code block, a segmented track.
    static let fill = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.05, darkAlpha: 0.065)
    static let grouped = fill
    /// Under the pointer.
    static let hover = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.045, darkAlpha: 0.055)
    /// Picked, open or pressed.
    static let selected = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.08, darkAlpha: 0.1)
    static let label = Color(light: 0x1B1B1D, dark: 0xEDEDF0)
    static let secondary = Color(light: 0x5C5C63, dark: 0xADADB5)
    static let tertiary = Color(light: 0x6B6B72, dark: 0x8C8C95)
    static let line = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.09, darkAlpha: 0.085)
    static let strongLine = Color(light: 0x000000, dark: 0xFFFFFF, lightAlpha: 0.16, darkAlpha: 0.16)
    static let trackOff = fill
    /// A segmented control's picked thumb.
    static let thumb = Color(light: 0xFFFFFF, dark: 0x3A3A3E)

    /// The system accent: one primary button per view, a picked option, the current step, focus.
    static let accent = Color.accentColor
    static let accentFill = Color.accentColor.opacity(0.12)

    /// Needs you, and only that: asks, gates and agents waiting.
    static let ask = Color(light: 0xB4540A, dark: 0xF0A35E)
    static let askFill = Color(light: 0xD66E14, dark: 0xF0A35E, lightAlpha: 0.1, darkAlpha: 0.12)
    static let askLine = Color(light: 0xD66E14, dark: 0xF0A35E, lightAlpha: 0.28, darkAlpha: 0.3)

    static let ok = Color(light: 0x23845A, dark: 0x5CC491)
    static let okFill = Color(light: 0x23845A, dark: 0x5CC491, lightAlpha: 0.1, darkAlpha: 0.12)
    /// Failed, and nothing else.
    static let bad = Color(light: 0xC2332B, dark: 0xF07B73)
    static let badFill = Color(light: 0xC2332B, dark: 0xF07B73, lightAlpha: 0.08, darkAlpha: 0.12)
    /// In review.
    static let merged = Color(light: 0x7A50C7, dark: 0xB397EE)
    static let mergedFill = Color(light: 0x7A50C7, dark: 0xB397EE, lightAlpha: 0.1, darkAlpha: 0.14)

    static let live = ok
    /// Being worked on.
    static let working = Color(light: 0xB97F1C, dark: 0xD99A22)
    static let waiting = ask
}

/// The type scale: SF Pro at the preview's sizes. Body 400, what is read first 510, headings 590. Nothing below 11 pt.
enum TextStyle {
    static let display = Font.system(size: 22, weight: .semibold)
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
    func displayStyle() -> some View { font(TextStyle.display).tracking(-0.33) }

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
    static let names = ["Planned", "Building", "In review", "Merged", "On QA", "Verified", "In prod"]

    let stage: String
    var width: CGFloat = 84
    var isLarge = false

    static func name(_ stage: String) -> String {
        stages.firstIndex(of: stage).map { names[$0] } ?? stage.sentence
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

/// A session's health: working (green), quiet for a while (grey), waiting on you (orange), or gone (a ring).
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
        case "working", "busy", "running", "live": state = .working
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
            case .quiet: Circle().fill(Ink.tertiary)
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
    /// The owner of this Mac, by id and name: "You", their id and their name all draw the same avatar.
    nonisolated(unsafe) static var owner = (id: "", name: "")

    /// The name the avatar is drawn for: the owner's own name for any of the ways a page names them.
    private var drawn: String {
        let owner = Self.owner
        guard !owner.name.isEmpty else { return name }
        return [owner.id.lowercased(), owner.name.lowercased(), "you"].contains(name.lowercased()) ? owner.name : name
    }

    private static let colors: [Color] = [
        Color(light: 0x8A6BD1, dark: 0x8A6BD1), Color(light: 0x2F8F83, dark: 0x2F8F83), Color(light: 0xC0673A, dark: 0xC0673A),
        Color(light: 0x5A6270, dark: 0x5A6270), Color(light: 0x3D7BC4, dark: 0x3D7BC4), Color(light: 0xA4506B, dark: 0xA4506B),
    ]

    var body: some View {
        let letter = drawn.trimmingCharacters(in: .whitespaces).first.map { String($0).uppercased() } ?? "–"
        Text(letter)
            .font(.system(size: size * 0.5, weight: .semibold))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(Self.color(for: drawn)))
            .help(name)
            .accessibilityLabel(name)
    }

    static func color(for name: String) -> Color {
        var hash: UInt32 = 2_166_136_261
        for byte in name.lowercased().utf8 { hash = (hash ^ UInt32(byte)) &* 16_777_619 }
        return colors[Int(hash % UInt32(colors.count))]
    }
}

/// Copies text, then shows a check for a moment. Icon-only, with a tooltip.
struct CopyButton: View {
    let text: () -> String
    let help: String
    var symbol = "doc.on.doc"
    @State private var copied = false

    init(help: String, symbol: String = "doc.on.doc", text: @escaping () -> String) {
        self.help = help
        self.symbol = symbol
        self.text = text
    }

    var body: some View {
        IconButton(copied ? "checkmark" : symbol, help: copied ? "Copied" : help) {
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

/// A button whose work takes a moment: it shows progress on itself and takes no second press until the work ends.
/// Every other button keeps working.
struct ActionButton<Title: View>: View {
    var role: ButtonRole?
    let action: () async -> Void
    @ViewBuilder let title: () -> Title
    @State private var running = false

    init(role: ButtonRole? = nil, action: @escaping () async -> Void, @ViewBuilder title: @escaping () -> Title) {
        self.role = role
        self.action = action
        self.title = title
    }

    var body: some View {
        Button(role: role) {
            running = true
            Task {
                await action()
                running = false
            }
        } label: {
            title()
                .opacity(running ? 0 : 1)
                .overlay { if running { ProgressView().controlSize(.small) } }
        }
        .disabled(running)
        .help(running ? "Working on it" : "")
    }
}

extension Text {
    /// One line that fades out at the end when it is longer than its room, instead of ending in "…".
    func fadesOut() -> some View {
        lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
            .clipped()
            .mask {
                HStack(spacing: 0) {
                    Rectangle()
                    LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: 22)
                }
            }
    }
}

extension View {
    /// Off while `why` holds a reason, which its tooltip then gives.
    @ViewBuilder
    func off(_ why: String?) -> some View {
        if let why { disabled(true).help(why) } else { self }
    }
}

extension ActionButton where Title == Text {
    init(_ title: String, role: ButtonRole? = nil, action: @escaping () async -> Void) {
        self.init(role: role, action: action) { Text(title) }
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
        .font(.system(size: 12, weight: .medium))
        .foregroundStyle(Ink.tertiary)
        .padding(.horizontal, 10)
        .padding(.top, 14)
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
                Text(title).font(TextStyle.headline).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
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

/// A row in a list group: a fill under the pointer and while pressed or picked.
struct ListRow<Content: View>: View {
    var isSelected = false
    let action: (() -> Void)?
    @ViewBuilder var content: () -> Content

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
            .contentShape(Rectangle())
        if let action {
            Button(action: action) { row }.buttonStyle(.row(selected: isSelected))
        } else {
            row
        }
    }
}

/// A placeholder for a view with nothing to show yet. Nothing shows for half a second, so a quick load flashes
/// nothing; then it fades in.
struct LoadingMark: View {
    @State private var isShown = false

    var body: some View {
        ProgressView()
            .controlSize(.small)
            .opacity(isShown ? 1 : 0)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .task {
                try? await Task.sleep(for: .milliseconds(500))
                withAnimation(.easeOut(duration: 0.15)) { isShown = true }
            }
            .accessibilityLabel("Loading")
    }
}
