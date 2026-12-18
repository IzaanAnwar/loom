import SwiftUI

/// One item on a line: its status, its short name, its PR or what it waits for, its agent, its repo and how long it
/// has been where it is. A list can hold hundreds, so a line is a few texts and two drawn marks, with one tooltip
/// that says everything its marks stand for.
struct WorkRow: View {
    let model: TodayModel
    let item: BoardItem
    var finished = false
    /// False in a group already named for what it waits on, so each line does not say it again.
    var showsAsk = true
    /// False where every line is the same agent's.
    var showsAgent = true
    @State private var compact = false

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
            if showsAgent, let health = item.health { AgentMark(name: health.session, state: health.state, minutes: health.minutes, size: 16) }
            // Below 640 pt a line keeps its mark, name and fact; the repo and the age give their room to the name.
            if !compact {
                if !finished {
                    Text(model.repoNames[item.repo ?? ""] ?? item.repo ?? "")
                        .font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(1)
                        .frame(width: 96, alignment: .trailing)
                }
                Text(finished ? item.finishedAt.map(finishedWhen) ?? "" : item.since.map(age) ?? "")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary).monospacedDigit().lineLimit(1)
                    .frame(minWidth: 38, alignment: .trailing)
            }
        }
        .font(TextStyle.body)
        .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { compact = $0 }
        .help(item.tooltip(finished: finished))
    }
}

/// What a line says after the name: what it waits for, else its PR and whether its checks failed.
struct ItemFact: View {
    let item: BoardItem
    var showsAsk = true

    var body: some View {
        if item.ask != nil && showsAsk {
            Text("Waits on you").font(TextStyle.callout).foregroundStyle(Ink.ask).lineLimit(1).fixedSize()
        } else if let pr = item.pr {
            PullRequestMark(pr: pr)
        }
    }
}

extension BoardItem {
    /// The colour of a card's edge: only for what is wrong or waits on you, in any grouping. A status's own colour
    /// lives in its column's head and its line's mark, so an edge that only repeats the column is left off.
    var exceptionHue: Color? {
        if ask != nil || place == .needsYou { return Ink.ask }
        if pr?.isFailing == true { return Ink.bad }
        return nil
    }

    /// A line's or card's one tooltip: the full title, then what its marks and short words stand for.
    func tooltip(finished: Bool) -> String {
        var lines = [title]
        if ask != nil { lines.append(askName ?? "It waits on your answer") }
        if let pr { lines.append(["Pull request #\(pr.number), \(pr.status.lowercased())", pr.title].compactMap { $0 }.joined(separator: ": ")) }
        if let health { lines.append(health.words) }
        if let repo { lines.append("Repo: \(repo)") }
        if finished, let finishedAt { lines.append("Finished \(finishedAt.formatted(date: .abbreviated, time: .shortened))") }
        if !finished, let since { lines.append("In this step since \(since.formatted(date: .abbreviated, time: .shortened))") }
        return lines.joined(separator: "\n")
    }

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

/// When something finished, as short as it can be said: "2:14 PM" today, "Tue" this week, "12 Dec" before.
func finishedWhen(_ date: Date) -> String {
    let calendar = Calendar.current
    if calendar.isDateInToday(date) { return date.formatted(date: .omitted, time: .shortened) }
    if let week = calendar.dateInterval(of: .weekOfYear, for: .now), week.contains(date) { return date.formatted(.dateTime.weekday(.abbreviated)) }
    return date.formatted(.dateTime.day().month(.abbreviated))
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
/// check once ready to ship, dashed while nothing moves. Drawn in one pass, so a long list pays for it once a line.
struct StatusMark: View {
    let place: Place?
    var stage = "planned"
    var ended: String?

    var body: some View {
        Canvas { context, box in
            let rect = CGRect(origin: .zero, size: box)
            let ring = Circle().path(in: rect.insetBy(dx: 2.15, dy: 2.15))
            func symbol(_ name: String, _ color: Color) {
                var image = context.resolve(Image(systemName: name))
                image.shading = .color(color)
                context.draw(image, in: rect)
            }
            func slice(_ color: Color, to end: Double) {
                let inner = rect.insetBy(dx: 5, dy: 5)
                var pie = Path()
                pie.move(to: CGPoint(x: inner.midX, y: inner.midY))
                pie.addArc(center: CGPoint(x: inner.midX, y: inner.midY), radius: inner.width / 2,
                           startAngle: .degrees(-90), endAngle: .degrees(end), clockwise: false)
                pie.closeSubpath()
                context.stroke(ring, with: .color(color), lineWidth: 1.3)
                context.fill(pie, with: .color(color))
            }
            switch place {
            case .needsYou?: symbol("exclamationmark.circle", Ink.ask)
            case .workedOn?: slice(Ink.working, to: 90)
            case .inReview?: slice(Ink.merged, to: 180)
            case .readyToShip?: symbol("checkmark.circle", Ink.ok)
            case .notMoving?: context.stroke(ring, with: .color(Ink.tertiary), style: StrokeStyle(lineWidth: 1.3, dash: [2.2, 2.2]))
            case nil where ended != nil || stage == "in_prod": symbol("checkmark.circle", Ink.tertiary)
            case nil: context.stroke(ring, with: .color(Ink.tertiary), lineWidth: 1.3)
            }
        }
        .frame(width: 16, height: 16)
        .accessibilityElement()
        .accessibilityLabel(place?.title ?? StageTrack.name(stage))
    }
}



