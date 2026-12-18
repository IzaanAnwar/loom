import SwiftUI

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
        case .neutral: Ink.fill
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
        guard let current else { return Ink.fill }
        if step < current { return Ink.tertiary }
        if step == current { return Ink.accent }
        return Ink.fill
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
                Circle().fill(Ink.ok).overlay(Circle().stroke(Ink.ok.opacity(0.18), lineWidth: 3).padding(-1.5))
            case .quiet: Circle().fill(Ink.tertiary)
            case .waits: Circle().fill(Ink.ask)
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

/// A fact's mark beside its words: a passed check is a quiet grey tick, and only a failure takes colour.
struct FactMark: View {
    let symbol: String
    var isFailure = false

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 12))
            .foregroundStyle(isFailure ? Ink.bad : Ink.tertiary)
            .frame(width: 16)
    }
}
