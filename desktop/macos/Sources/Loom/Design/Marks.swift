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
    enum Health { case turning, quiet, waits, off }
    let state: Health
    var size: CGFloat = 7

    init(_ state: Health, size: CGFloat = 7) {
        self.state = state
        self.size = size
    }

    /// A session's state as loom words it: at work, waiting on the owner, quiet, or gone.
    init(word: String?, size: CGFloat = 7) {
        switch word {
        case "working", "busy", "running", "live": state = .turning
        case "waits": state = .waits
        case "quiet", "idle": state = .quiet
        default: state = .off
        }
        self.size = size
    }

    var body: some View {
        Group {
            switch state {
            case .turning: Spinner(size: size + 4, color: Ink.secondary)
            case .quiet: Circle().fill(Ink.tertiary).frame(width: size, height: size)
            case .waits: Circle().fill(Ink.ask).frame(width: size, height: size)
            case .off: Circle().strokeBorder(Ink.tertiary, lineWidth: 1.5).frame(width: size, height: size)
            }
        }
        .accessibilityHidden(true)
    }
}

/// A person's initial on a muted colour of their own.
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

    static func color(for name: String) -> Color { colors[stableIndex(of: name, in: colors.count)] }
}

/// The same place in a list of `count` for the same text, on every run and every Mac: a name's or a repo's colour.
nonisolated func stableIndex(of text: String, in count: Int) -> Int {
    var hash: UInt32 = 2_166_136_261
    for byte in text.lowercased().utf8 { hash = (hash ^ UInt32(byte)) &* 16_777_619 }
    return Int(hash % UInt32(count))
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
/// as a small mark on the corner: turning while it works, orange while it waits on you, nothing while idle. A session
/// that is quiet or gone is drawn faded.
struct AgentMark: View {
    let name: String
    let state: String?
    var size: CGFloat = 18

    var body: some View {
        let health = HealthDot(word: state).state
        Avatar(name: name, size: size)
            .opacity(health == .off ? 0.45 : health == .quiet ? 0.7 : 1)
            .overlay(alignment: .bottomTrailing) {
                Group {
                    switch health {
                    case .turning: Spinner(size: size * 0.5, color: Ink.secondary)
                    case .waits: Circle().fill(Ink.ask).frame(width: size * 0.4, height: size * 0.4)
                    case .quiet, .off: EmptyView()
                    }
                }
                .background(Circle().fill(Ink.window).padding(-1.5))
                .offset(x: 2, y: 2)
            }
            .help(Self.words(name, state))
            .accessibilityLabel(Self.words(name, state))
    }

    /// What the mark says: "Kaze is working", "Aki waits on you".
    static func words(_ name: String, _ state: String?) -> String {
        switch HealthDot(word: state).state {
        case .turning: "\(name) is working"
        case .waits: "\(name) waits on your answer"
        case .quiet: "\(name) is idle"
        case .off: "\(name) has been quiet a while"
        }
    }
}

/// A repo's own colour, as a small dot before its name, so one repo reads the same in every list.
struct RepoMark: View {
    let repo: String

    private static let colors: [Color] = [
        Color(light: 0x6E8FB5, dark: 0x8AA8CC), Color(light: 0x7FA67A, dark: 0x96BE91), Color(light: 0xB58C6E, dark: 0xCCA488),
        Color(light: 0x9A7DB5, dark: 0xB29ACC), Color(light: 0x6FA7A3, dark: 0x89C0BC), Color(light: 0xB57D8E, dark: 0xCC97A7),
        Color(light: 0xA6A06E, dark: 0xBEB888),
    ]

    var body: some View {
        Circle().fill(Self.color(for: repo)).frame(width: 6, height: 6).accessibilityHidden(true)
    }

    static func color(for repo: String) -> Color { colors[stableIndex(of: repo, in: colors.count)] }
}

/// A pull request beside an item: its mark and number, and its checks as a small tick, cross or clock. Only failed
/// checks take colour. Hovered, it says the PR's title and where its checks are.
struct PullRequestMark: View {
    let pr: AgentCard.PullRequest

    private var failed: Bool { pr.ci == "failure" && pr.state == "open" }

    private var checks: String? {
        guard pr.state != "merged" else { return nil }
        switch pr.ci {
        case "success": return "checkmark"
        case "failure": return "xmark"
        case "pending": return "clock"
        default: return nil
        }
    }

    var body: some View {
        HStack(spacing: 3) {
            Image(systemName: pr.state == "merged" ? "arrow.triangle.merge" : "arrow.triangle.pull").font(Glyph.fact)
            Text("#\(String(pr.number))").monospacedDigit()
            if let checks { Image(systemName: checks).font(Glyph.fact) }
        }
        .font(TextStyle.callout)
        .foregroundStyle(failed ? Ink.bad : Ink.tertiary)
        .lineLimit(1)
        .fixedSize()
        .help([pr.title, "Pull request #\(pr.number), \(pr.words)"].compactMap { $0 }.joined(separator: "\n"))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Pull request \(pr.number), \(pr.words)")
    }
}
