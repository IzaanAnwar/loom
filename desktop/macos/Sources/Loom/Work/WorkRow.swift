import SwiftUI

/// One item on a line: its status, its short name, its PR or what it waits for, its repo and how long it has been
/// where it is.
struct WorkRow: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false
    /// False in a group already named for what it waits on, so each line does not say it again.
    var showsAsk = true
    @State private var width: CGFloat = 800

    /// Below 640 pt a line keeps its mark, name and fact; the repo and the age give their room to the name.
    private var compact: Bool { width < 640 }

    var body: some View {
        HStack(spacing: 11) {
            StatusMark(place: finished ? .readyToShip : item.place, stage: item.stage, ended: item.ended)
            if model.shell.renaming == item.selection {
                TitleField(title: item.title, font: .body) { title in
                    if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
                }
            } else {
                Text(item.short).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.tail)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            ItemFact(item: item, showsAsk: showsAsk)
            if let health = item.health { AgentMark(name: health.session, state: health.state, size: 16) }
            if !finished && !compact {
                HStack(spacing: 5) {
                    if let repo = item.repo { RepoMark(repo: repo) }
                    Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "").foregroundStyle(Ink.tertiary).lineLimit(1)
                }
                .font(TextStyle.callout)
                .frame(width: 96, alignment: .trailing)
                .help(item.repo ?? "No repo")
            }
            if !compact {
                Text(item.since.map(age) ?? "")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary).monospacedDigit()
                    .frame(width: 38, alignment: .trailing)
                    .help(item.since.map { "In this step since \($0.formatted(date: .abbreviated, time: .shortened))" } ?? "")
            }
        }
        .font(TextStyle.body)
        .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { width = $0 ? 600 : 800 }
        .help(item.title)
    }
}

/// What a line says after the name: what it waits for, else its PR and whether its checks failed.
struct ItemFact: View {
    let item: BoardItem
    var showsAsk = true

    var body: some View {
        Group {
            if item.ask != nil && showsAsk {
                Text("Waits on you").foregroundStyle(Ink.ask).help(item.askName ?? "It waits on your answer")
            } else if let pr = item.pr {
                PullRequestMark(pr: pr)
            }
        }
        .font(TextStyle.callout)
        .lineLimit(1)
        .fixedSize()
    }
}

extension BoardItem {
    /// What VoiceOver reads for its line or card, in words rather than marks: the name, where it sits, what it waits
    /// on or its PR, its repo, and how long it has been in this step ("3 days", not "3d").
    var spoken: String {
        var parts = [short]
        if let place { parts.append(place.title) }
        if ask != nil { parts.append(askName ?? "waits on your answer") } else if let pr { parts.append(pr.words) }
        if let repo { parts.append(repo) }
        if let since { parts.append("in this step since \(since.formatted(.relative(presentation: .named, unitsStyle: .wide)))") }
        return parts.joined(separator: ", ")
    }
}

/// How long ago, in one short word: "7h", "1d", "37d".
nonisolated func age(_ date: Date) -> String {
    let minutes = max(0, Int(Date().timeIntervalSince(date) / 60))
    switch minutes {
    case ..<60: return "\(minutes)m"
    case ..<1440: return "\(minutes / 60)h"
    default: return "\(minutes / 1440)d"
    }
}

/// Where an item sits, as a small ring: needs you, half full while it is worked on, three quarters in review, a
/// check once ready to ship, dashed while nothing moves.
struct StatusMark: View {
    let place: Place?
    var stage = "planned"
    var ended: String?

    var body: some View {
        ZStack {
            switch place {
            case .needsYou?:
                Image(systemName: "exclamationmark.circle").foregroundStyle(Ink.ask)
            case .workedOn?:
                let hue = Place.workedOn.hue ?? Ink.tertiary
                ring(hue).overlay(Pie(start: -90, end: 90).fill(hue).padding(3.5))
            case .inReview?:
                let hue = Place.inReview.hue ?? Ink.tertiary
                ring(hue).overlay(Pie(start: 0, end: 270).fill(hue).padding(3.5))
            case .readyToShip?:
                Image(systemName: "checkmark.circle").foregroundStyle(Place.readyToShip.hue ?? Ink.tertiary)
            case .notMoving?:
                Circle().strokeBorder(Ink.tertiary, style: StrokeStyle(lineWidth: 1.3, dash: [2.2, 2.2])).padding(1.5)
            case nil:
                if ended != nil || stage == "in_prod" {
                    Image(systemName: "checkmark.circle").foregroundStyle(Ink.tertiary)
                } else {
                    Circle().strokeBorder(Ink.tertiary, lineWidth: 1.3).padding(1.5)
                }
            }
        }
        .font(Glyph.place)
        .frame(width: 16, height: 16)
        .accessibilityLabel(place?.title ?? StageTrack.name(stage))
    }

    private func ring(_ color: Color) -> some View {
        Circle().strokeBorder(color, lineWidth: 1.3).padding(1.5)
    }
}

/// A slice of a circle, clockwise from `start` to `end` degrees, 0 at three o'clock.
private nonisolated struct Pie: Shape {
    let start: Double
    let end: Double

    func path(in rect: CGRect) -> Path {
        var path = Path()
        let center = CGPoint(x: rect.midX, y: rect.midY)
        path.move(to: center)
        path.addArc(center: center, radius: min(rect.width, rect.height) / 2, startAngle: .degrees(start), endAngle: .degrees(end), clockwise: false)
        path.closeSubpath()
        return path
    }
}

extension AgentCard.PullRequest {
    /// "#418 CI passed", "#415 merged".
    var words: String {
        if state == "merged" { return "#\(number) merged" }
        switch ci {
        case "success": return "#\(number) CI passed"
        case "failure": return "#\(number) CI failed"
        case "pending": return "#\(number) CI running"
        default: return "#\(number)"
        }
    }
}
