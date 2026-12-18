import SwiftUI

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

/// A session at a glance, the same everywhere: a turning ring while it works, an orange dot while it waits on you, a
/// grey dot while idle, an empty ring once quiet or gone.
struct HealthDot: View {
    let state: SessionState
    var size: CGFloat = 7

    init(_ state: SessionState, size: CGFloat = 7) {
        self.state = state
        self.size = size
    }

    var body: some View {
        Group {
            switch state {
            case .working: Spinner(size: size + 4, color: Ink.secondary)
            case .quiet: Circle().fill(Ink.tertiary).frame(width: size, height: size)
            case .waits: Circle().fill(Ink.ask).frame(width: size, height: size)
            case .gone: Circle().strokeBorder(Ink.tertiary, lineWidth: 1.5).frame(width: size, height: size)
            }
        }
        .accessibilityHidden(true)
    }
}

/// A person's or agent's initial on a colour of their own.
struct Avatar: View {
    let name: String
    var size: CGFloat = 20
    /// The owner of this Mac, by id and name: "You", their id and their name all draw the same avatar.
    static var owner = (id: "", name: "")

    /// The name the avatar is drawn for: the owner's own name for any of the ways a page names them.
    private var drawn: String {
        let owner = Self.owner
        guard !owner.name.isEmpty else { return name }
        return [owner.id.lowercased(), owner.name.lowercased(), "you"].contains(name.lowercased()) ? owner.name : name
    }

    var body: some View {
        let place = AvatarColors.place(of: drawn)
        Text(AvatarColors.letters(drawn, place: place))
            .font(Glyph.avatar(size))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(AvatarColors.hues[place % AvatarColors.hues.count]))
            .help(self.name)
            .accessibilityLabel(self.name)
    }
}

/// Each name's colour, handed out in the order names first show on this Mac and kept, so the first eight never share
/// one. None is a state's colour (orange, green, purple, blue-green, red), so a state's dot always reads against them.
enum AvatarColors {
    static let hues: [Color] = [0x3D7BC3, 0x5A5FC8, 0xC04A78, 0x8B5E3C, 0x596270, 0x7A7A2E, 0x9A4FA0, 0x4A4A52]
        .map { Color(light: $0, dark: $0) }

    private static var places = UserDefaults.standard.dictionary(forKey: SettingKey.avatarColors) as? [String: Int] ?? [:]

    /// A name's initial; past the colours, where a name shares one, its first two letters.
    static func letters(_ name: String, place: Int) -> String {
        let letters = name.trimmingCharacters(in: .whitespaces).prefix(place < hues.count ? 1 : 2)
        return letters.isEmpty ? "–" : letters.prefix(1).uppercased() + letters.dropFirst().lowercased()
    }

    /// Where a name stands in the order names first showed: its colour, and past the last colour, its letters.
    static func place(of name: String) -> Int {
        let key = name.lowercased()
        if let place = places[key] { return place }
        let place = places.count
        places[key] = place
        UserDefaults.standard.set(places, forKey: SettingKey.avatarColors)
        return place
    }
}

/// A fact's mark beside its words: a passed check is a quiet grey tick, and only a failure takes colour.
struct FactMark: View {
    let symbol: String
    var isFailure = false

    var body: some View {
        Image(systemName: symbol)
            .font(Glyph.fact)
            .foregroundStyle(isFailure ? Ink.bad : Ink.tertiary)
            .frame(width: 16)
    }
}

extension Place {
    /// The colour that marks an item here, the same on its ring, a card's edge and a column's head. Nothing for what
    /// is not moving: grey says that.
    var hue: Color? {
        switch self {
        case .needsYou: Ink.ask
        case .workedOn: Ink.working
        case .inReview: Ink.merged
        case .readyToShip: Ink.ok
        case .notMoving: nil
        }
    }
}

/// An agent: its initial on its own colour, the same in the sidebar, on a card and in the room, with what it is doing
/// as a small mark on the corner: orange while it waits on you, a blue-green dot while it works (turning, where
/// `turns` asks for it), nothing while idle. A session that is quiet or gone is drawn faded. Drawn, not built from
/// views, so a list of hundreds of lines stays cheap.
struct AgentMark: View {
    let name: String
    let state: SessionState
    let minutes: Int
    var size: CGFloat = 18
    /// Turns while it works: for the few places that show agents, not for every line of a list.
    var turns = false

    var body: some View {
        let place = AvatarColors.place(of: name)
        let letters = AvatarColors.letters(name, place: place)
        Canvas { context, box in
            let hue = AvatarColors.hues[place % AvatarColors.hues.count]
            context.opacity = state == .gone ? 0.45 : state == .quiet ? 0.7 : 1
            context.fill(Circle().path(in: CGRect(origin: .zero, size: box)), with: .color(hue))
            context.draw(Text(letters).font(Glyph.avatar(size)).foregroundStyle(.white), at: CGPoint(x: box.width / 2, y: box.height / 2))
            context.opacity = 1
            let dot = size * 0.4
            let corner = CGRect(x: box.width - dot + 2, y: box.height - dot + 2, width: dot, height: dot)
            switch state {
            case .waits:
                context.fill(Circle().path(in: corner.insetBy(dx: -1.5, dy: -1.5)), with: .color(Ink.window))
                context.fill(Circle().path(in: corner), with: .color(Ink.ask))
            case .working where !turns:
                context.fill(Circle().path(in: corner.insetBy(dx: -1.5, dy: -1.5)), with: .color(Ink.window))
                context.fill(Circle().path(in: corner), with: .color(Ink.working))
            default:
                break
            }
        }
        .frame(width: size, height: size)
        .overlay(alignment: .bottomTrailing) {
            if turns && state == .working {
                Spinner(size: size * 0.5, color: Ink.secondary)
                    .background(Circle().fill(Ink.window).padding(-1.5))
                    .offset(x: 2, y: 2)
            }
        }
        // No tooltip of its own: a line or a card says it in its one tooltip, and the sidebar and a page's head in words.
        .accessibilityElement()
        .accessibilityLabel(state.words(name, minutes: minutes))
    }
}

/// A pull request beside an item: its mark and number, and its checks as a small tick, cross or clock. Only failed
/// checks take colour. One line of text with its symbols inline, so it costs a list what one text costs.
struct PullRequestMark: View {
    let pr: AgentCard.PullRequest

    private var checks: String? {
        guard pr.state == .open else { return nil }
        switch pr.checks {
        case .passed: return "checkmark"
        case .failed: return "xmark"
        case .running: return "clock"
        case .none: return nil
        }
    }

    var body: some View {
        let mark = Text(Image(systemName: pr.state == .merged ? "arrow.triangle.merge" : "arrow.triangle.pull")).font(Glyph.fact)
        let number = Text(" #\(String(pr.number))").monospacedDigit()
        Text("\(mark)\(number)\(checks.map { Text(" ") + Text(Image(systemName: $0)).font(Glyph.fact) } ?? Text(""))")
            .font(TextStyle.callout)
            .foregroundStyle(pr.isFailing ? Ink.bad : Ink.tertiary)
            .lineLimit(1)
            .fixedSize()
            .accessibilityLabel("Pull request \(pr.number), \(pr.status.lowercased())")
    }
}
