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
/// grey dot once quiet, an empty ring once gone.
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

extension EnvironmentValues {
    /// Each present name's colour, by lowercased name: set by the window from the model, which hands them out.
    @Entry var avatarHues: [String: Int] = [:]
}

/// A person's or agent's initial on a colour of their own.
struct Avatar: View {
    let name: String
    var size: CGFloat = 20
    /// The owner of this Mac, by id and name: "You", their id and their name all draw the same avatar.
    static var owner = (id: "", name: "")
    @Environment(\.avatarHues) private var hues

    /// The name the avatar is drawn for: the owner's own name for any of the ways a page names them.
    private var drawn: String {
        let owner = Self.owner
        guard !owner.name.isEmpty else { return name }
        return [owner.id.lowercased(), owner.name.lowercased(), "you"].contains(name.lowercased()) ? owner.name : name
    }

    var body: some View {
        let look = AvatarColors.look(of: drawn, in: hues)
        Text(look.letters)
            .font(Glyph.avatar(size))
            .foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(AvatarColors.hues[look.hue]))
            .help(self.name)
            .accessibilityLabel(self.name)
    }
}

/// Each name's colour. The names present now (the owner and the live sessions) each hold one of eight colours, kept
/// while they stay and freed when they leave, so no two present names ever share one. Any other name, as an old
/// message's sender, takes a colour from its spelling and says two letters, so it never passes for a present one.
/// In each look, each is at least 30° of hue from the others and 15° from every state's colour (`Palette`); one
/// within 20° of a state's hue sits at least 10 points of lightness from it. White initials read at 4.5:1 or better and
/// the disc at 3:1 on the window. Fourteen hues 30° apart would need 420°, and eight 30° apart with 20° to every state
/// do not fit the arcs the states leave (seven do), hence the narrower gap and the lightness. Lightness is why each look
/// has its own value: in light, darker than the states' text colours; in dark, as light as white initials allow, and
/// darker than the states' light dark-look values. None is grey: a grey bar reads as people and a grey avatar as idle.
nonisolated enum AvatarColors {
    static let values: [Palette.Pair] = [
        (0x3D45B6, 0x6067CA), (0xC14672, 0xAF3A64), (0x447F2F, 0x3A7226), (0x723399, 0x9043C0),
        (0x645325, 0x7F682A), (0xBF40AE, 0xA83899), (0x67782F, 0x5C6D24), (0x165826, 0x27753A),
    ]
    static let hues: [Color] = values.map { Color($0) }

    /// The colours for the names present now. A name keeps the colour it was given for as long as it holds one, through
    /// a refresh that lists nobody; a new name takes the lowest free colour, and only when none is free takes one back
    /// from a name no longer present, whose session ended. A name that still finds none goes without and is drawn by
    /// its spelling.
    static func assign(_ held: [String: Int], to present: [String]) -> [String: Int] {
        let names = present.map { $0.lowercased() }
        var kept = held.filter { hues.indices.contains($0.value) }
        for name in names where kept[name] == nil {
            if let free = hues.indices.first(where: { !kept.values.contains($0) }) {
                kept[name] = free
                continue
            }
            guard let gone = kept.filter({ !names.contains($0.key) }).min(by: { $0.value < $1.value }) else { break }
            kept[gone.key] = nil
            kept[name] = gone.value
        }
        return kept
    }

    /// How a name is drawn: its own colour and initial when it holds one, else a colour from its spelling and the
    /// letters that tell it apart.
    static func look(of name: String, in held: [String: Int]) -> (hue: Int, letters: String) {
        if let hue = held[name.lowercased()] { return (hue, initial(name)) }
        return (spelling(name), letters(name))
    }

    static func initial(_ name: String) -> String {
        name.trimmingCharacters(in: .whitespaces).first.map { String($0).uppercased() } ?? "–"
    }

    /// Two or three characters from the most telling part of a name: "Hikari" says "Hi", and a subagent named for
    /// its parent says its own part, "Kaze/builder-59" as "b59" and "Kaze/builder-159" as "159", so siblings never read
    /// alike.
    static func letters(_ name: String) -> String {
        let last = name.split(separator: "/").last.map(String.init) ?? name
        let parts = last.split(separator: "-")
        if parts.count > 1, let number = parts.last, number.allSatisfy(\.isNumber), let first = parts.first?.first {
            return number.count <= 2 ? String(first).lowercased() + number : String(number.suffix(3))
        }
        let trimmed = last.trimmingCharacters(in: .whitespaces)
        guard let first = trimmed.first else { return "–" }
        return String(first).uppercased() + trimmed.dropFirst().prefix(1).lowercased()
    }

    /// A colour from a name's spelling (FNV-1a), the same on every Mac and every launch.
    static func spelling(_ name: String) -> Int {
        var hash: UInt32 = 2_166_136_261
        for byte in name.lowercased().utf8 { hash = (hash ^ UInt32(byte)) &* 16_777_619 }
        return Int(hash % UInt32(hues.count))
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
    @Environment(\.avatarHues) private var hues

    var body: some View {
        let look = AvatarColors.look(of: name, in: hues)
        Canvas { context, box in
            let hue = AvatarColors.hues[look.hue]
            context.opacity = state == .gone ? 0.45 : state == .quiet ? 0.7 : 1
            context.fill(Circle().path(in: CGRect(origin: .zero, size: box)), with: .color(hue))
            context.draw(Text(look.letters).font(Glyph.avatar(size)).foregroundStyle(.white), at: CGPoint(x: box.width / 2, y: box.height / 2))
            context.opacity = 1
            // The state's dot sits in the corner on a ring of the window's colour, all inside the mark's own square.
            let ring = size * 0.45
            let corner = CGRect(x: box.width - ring, y: box.height - ring, width: ring, height: ring)
            let dot: Color? = switch state {
            case .waits: Ink.ask
            case .working where !turns: Ink.working
            default: nil
            }
            if let dot {
                context.fill(Circle().path(in: corner), with: .color(Ink.window))
                context.fill(Circle().path(in: corner.insetBy(dx: 1.5, dy: 1.5)), with: .color(dot))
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

/// A pull request beside an item: its number, "checks failed" in red when they did, and the merge mark once merged.
/// Passing and running checks say nothing: only what needs a look takes words or colour. One text, so it costs a
/// list what one text costs.
struct PullRequestMark: View {
    let pr: AgentCard.PullRequest

    var body: some View {
        let merge = pr.state == .merged ? Text("\(Image(systemName: "arrow.triangle.merge")) ").font(Glyph.fact) : Text(verbatim: "")
        let number = Text("#\(String(pr.number))").monospacedDigit()
        Text("\(merge)\(number)\(pr.isFailing ? " checks failed" : "")")
            .font(TextStyle.callout)
            .foregroundStyle(pr.isFailing ? Ink.bad : Ink.tertiary)
            .lineLimit(1)
            .fixedSize()
            .accessibilityLabel("Pull request \(pr.number), \(pr.status.lowercased())")
    }
}
