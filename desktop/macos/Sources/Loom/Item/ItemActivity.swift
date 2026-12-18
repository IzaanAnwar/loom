import SwiftUI

/// One timeline of what happened to the item, newest first, by day; filtered to facts, edits or messages.
struct ItemActivity: View {
    let entries: [TimelineEntry]
    @State private var filter = Filter.all

    enum Filter: String, CaseIterable { case all = "All", facts = "Facts", edits = "Edits", messages = "Messages" }

    private var shown: [TimelineEntry] {
        switch filter {
        case .all: entries
        case .facts: entries.filter { $0.kind == "fact" || $0.kind == "stage" }
        case .edits: entries.filter { $0.kind == "edit" }
        case .messages: entries.filter { $0.kind == "message" }
        }
    }

    private var days: [(day: String, entries: [TimelineEntry])] {
        let calendar = Calendar.current
        var order: [String] = []
        var byDay: [String: [TimelineEntry]] = [:]
        for entry in shown {
            let date = entry.at.loomDate ?? .distantPast
            let day = calendar.isDateInToday(date) ? "Today" : calendar.isDateInYesterday(date) ? "Yesterday"
                : date.formatted(.dateTime.weekday(.wide).day().month(.wide))
            if byDay[day] == nil { order.append(day) }
            byDay[day, default: []].append(entry)
        }
        return order.map { ($0, byDay[$0] ?? []) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Segments(selection: $filter, options: Filter.allCases.map { ($0, $0.rawValue) }).controlSize(.small)
            if shown.isEmpty {
                Text(filter == .all ? "Nothing has happened to it yet." : "No \(filter.rawValue.lowercased()) yet.")
                    .font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
            ForEach(days, id: \.day) { day in
                VStack(alignment: .leading, spacing: 0) {
                    Text(day.day).font(TextStyle.caption).foregroundStyle(Ink.tertiary).padding(.bottom, 4)
                    ForEach(day.entries) { entry in line(entry) }
                }
            }
        }
    }

    private func line(_ entry: TimelineEntry) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Text(entry.at.loomDate?.formatted(date: .omitted, time: .shortened) ?? "")
                .font(TextStyle.caption).monospacedDigit().foregroundStyle(Ink.tertiary)
                .frame(width: 44, alignment: .trailing)
                .padding(.top, 2)
            TimelineMark(tone: entry.tone)
            VStack(alignment: .leading, spacing: 3) {
                Text(entry.title)
                    .font(entry.kind == "stage" ? TextStyle.headline : TextStyle.body)
                    .foregroundStyle(Ink.label)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                if let detail = entry.detail {
                    Text(detail).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                }
                if entry.kind == "stage" { ToneChip("From a fact", tone: .accent) }
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 6)
        .accessibilityElement(children: .combine)
    }
}

/// A timeline's mark: a small circle whose icon and colour say what kind of fact it was.
struct TimelineMark: View {
    let tone: String

    var body: some View {
        let (symbol, fg, bg): (String, Color, Color) = switch tone {
        case "ok": ("checkmark", Ink.ok, Ink.okFill)
        case "bad": ("xmark", Ink.bad, Ink.badFill)
        case "merged": ("arrow.triangle.merge", Ink.merged, Ink.mergedFill)
        case "ask": ("exclamationmark", Ink.ask, Ink.askFill)
        case "stage": ("arrow.right", Ink.accent, Ink.accentFill)
        default: ("circle.fill", Ink.secondary, Ink.fill)
        }
        Image(systemName: symbol)
            .font(.system(size: symbol == "circle.fill" ? 4 : 8, weight: .bold))
            .foregroundStyle(fg)
            .frame(width: 18, height: 18)
            .background(Circle().fill(bg))
            .accessibilityHidden(true)
    }
}
