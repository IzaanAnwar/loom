// Charts follow the dataviz method: thin bars with rounded ends on one axis, a recessive grid, series in a fixed
// order that never changes with the data, a legend for two or more, values on hover.
import Charts
import SwiftUI

/// The chart series colours, in their fixed order. Orange means "needs you" everywhere else in the app, so the
/// reference palette's orange and red slots are left out. The first three pass the palette validator's colour-
/// blindness and normal-vision checks in both modes (blue, aqua, violet); aqua sits under 3:1 on white, so every
/// chart has a legend and its values on hover. Failures take `failed`, never a slot.
enum Series {
    static let slots: [Color] = [
        Color(light: 0x257DE0, dark: 0x338CED), Color(light: 0x00B894, dark: 0x00A888), Color(light: 0x6A4CE2, dark: 0x9887EF),
        Color(light: 0xF2A600, dark: 0xD28E05), Color(light: 0xEE7FAC, dark: 0xE24D8B), Color(light: 0x008A17, dark: 0x0AAC23),
    ]
    /// A failure as a mark: the app's failure red, stepped into the chart band for dark mode.
    static let failed = Color(light: Swatch.bad.light, dark: 0xEB6263)
    /// A count that only compares, such as people against each other: grey, so no status colour is borrowed.
    static let neutral = Color(light: 0x8E8E93, dark: 0x98989D)

    static func color(_ index: Int) -> Color { slots[min(index, slots.count - 1)] }
}

/// One report's column: its answer at the top, then what backs it, scrolling under the bar.
struct InsightsColumn<Content: View>: View {
    @ViewBuilder var content: () -> Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) { content() }
                .pageColumn()
        }
        .pageScroll()
    }
}

/// A few headline numbers in one line, divided by hairlines: the number, then what it counts.
struct StatLine: View {
    struct Stat: Identifiable {
        let value: String
        let label: String
        var help: String?
        var isBad = false
        var id: String { label }
    }

    let stats: [Stat]

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            ForEach(Array(stats.enumerated()), id: \.element.id) { index, stat in
                VStack(alignment: .leading, spacing: 3) {
                    Text(stat.value)
                        .font(TextStyle.display)
                        .tracking(-0.3)
                        .monospacedDigit()
                        .foregroundStyle(stat.isBad ? Ink.bad : Ink.label)
                        .contentTransition(.numericText())
                    Text(stat.label).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.leading, index == 0 ? 0 : 18)
                .overlay(alignment: .leading) { if index > 0 { Rectangle().fill(Ink.line).frame(width: 1) } }
                .help(stat.help ?? "")
                .accessibilityElement(children: .combine)
            }
        }
        .padding(.horizontal, 10)
        .padding(.bottom, 8)
    }
}

/// A chart on a raised card: what it counts, the chart, and its legend.
struct ChartCard<Chart: View>: View {
    let title: String
    let note: String
    @ViewBuilder var chart: () -> Chart

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(TextStyle.headline).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
            Text(note).font(TextStyle.callout).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
            chart().padding(.top, 12)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surface(Radius.group)
        .padding(.top, 14)
    }
}

/// One value of a series in one week.
struct WeekPoint: Identifiable, Equatable {
    let week: Date
    let series: String
    let value: Double
    var id: String { "\(series)|\(week.timeIntervalSince1970)" }
}

/// Weekly bars, stacked by series in their fixed order, with the week's values under the pointer.
struct WeekBars: View {
    let points: [WeekPoint]
    /// Every series this chart can show, in slot order; a series with no points keeps its colour.
    let series: [String]
    var colors: [String: Color] = [:]
    var unit: (Double) -> String = { short($0) }
    /// Parts of one whole stack; separate measures stand side by side.
    var stacked = true
    var height: CGFloat = 180
    @State private var hovered: Date?

    private func color(_ name: String) -> Color { colors[name] ?? Series.color(series.firstIndex(of: name) ?? 0) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Chart {
                ForEach(points) { point in
                    BarMark(x: .value("Week", point.week, unit: .weekOfYear), y: .value("Count", point.value), width: .ratio(stacked ? 0.62 : 0.8))
                        .foregroundStyle(color(point.series))
                        .position(by: .value("Series", stacked ? "" : point.series))
                        .cornerRadius(3)
                        // This week is not over: its bar is drawn lighter, and its tip says "so far".
                        .opacity((hovered == nil || Calendar.current.isDate(point.week, equalTo: hovered!, toGranularity: .weekOfYear) ? 1 : 0.45)
                                 * (Self.isThisWeek(point.week) ? 0.4 : 1))
                }
                if let hovered {
                    RuleMark(x: .value("Week", hovered, unit: .weekOfYear))
                        .foregroundStyle(Ink.strongLine)
                        .zIndex(-1)
                        .annotation(position: .top, overflowResolution: .init(x: .fit(to: .chart), y: .disabled)) { tip(hovered) }
                }
            }
            .chartLegend(.hidden)
            .chartXAxis {
                AxisMarks(values: .stride(by: .weekOfYear, count: 2)) { _ in
                    AxisValueLabel(format: .dateTime.day().month(.abbreviated)).font(TextStyle.footnote).foregroundStyle(Ink.tertiary)
                }
            }
            .chartYAxis {
                AxisMarks(position: .trailing, values: .automatic(desiredCount: 4)) { value in
                    AxisGridLine().foregroundStyle(Ink.line)
                    AxisValueLabel { if let n = value.as(Double.self) { Text(unit(n)).font(TextStyle.footnote).foregroundStyle(Ink.tertiary) } }
                }
            }
            .chartOverlay { proxy in
                GeometryReader { box in
                    Rectangle().fill(.clear).contentShape(Rectangle())
                        .onContinuousHover { phase in
                            switch phase {
                            case .active(let at):
                                guard let plot = proxy.plotFrame else { return }
                                hovered = proxy.value(atX: at.x - box[plot].origin.x, as: Date.self)
                            case .ended:
                                hovered = nil
                            }
                        }
                }
            }
            .frame(height: height)
            .accessibilityElement()
            .accessibilityLabel(summary)
            if series.count > 1 { Legend(names: series, color: color) }
        }
    }

    private func tip(_ week: Date) -> some View {
        let rows = series.compactMap { name in
            points.first { $0.series == name && Calendar.current.isDate($0.week, equalTo: week, toGranularity: .weekOfYear) }
        }
        return VStack(alignment: .leading, spacing: 3) {
            Text("Week of \(week.formatted(.dateTime.day().month(.wide)))\(Self.isThisWeek(week) ? ", so far" : "")")
                .font(TextStyle.eyebrow).foregroundStyle(Ink.label)
            ForEach(rows) { row in
                HStack(spacing: 6) {
                    RoundedRectangle(cornerRadius: 2).fill(color(row.series)).frame(width: 8, height: 8)
                    Text(row.series).foregroundStyle(Ink.secondary)
                    Spacer(minLength: 10)
                    Text(unit(row.value)).monospacedDigit().foregroundStyle(Ink.label)
                }
                .font(TextStyle.footnote)
            }
        }
        .padding(8)
        .frame(minWidth: 150)
        .background(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).fill(Ink.card).elevation(.raised))
        .overlay(RoundedRectangle(cornerRadius: Radius.row, style: .continuous).strokeBorder(Ink.line))
    }

    /// loom's weeks start Monday 00:00 UTC, whatever this Mac's calendar says: the current one is the week now falls in.
    private static func isThisWeek(_ week: Date) -> Bool {
        let now = Date()
        return week <= now && now < week.addingTimeInterval(7 * 86_400)
    }

    /// What the chart shows, for VoiceOver: each series' total and its busiest week.
    private var summary: String {
        series.compactMap { name in
            let mine = points.filter { $0.series == name }
            guard let top = mine.max(by: { $0.value < $1.value }) else { return nil }
            return "\(name): \(unit(mine.map(\.value).reduce(0, +))) in all, most in the week of \(top.week.formatted(.dateTime.day().month(.wide)))"
        }
        .joined(separator: ". ")
    }
}

/// Daily bars, stacked by series in their fixed order: one bar per day that has any value.
struct DayBars: View {
    let points: [WeekPoint]
    let series: [String]
    var colors: [String: Color] = [:]
    var unit: (Double) -> String = { short($0) }
    var height: CGFloat = 160

    private func color(_ name: String) -> Color { colors[name] ?? Series.color(series.firstIndex(of: name) ?? 0) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Chart(points) { point in
                BarMark(x: .value("Day", point.week, unit: .day), y: .value("Value", point.value), width: .ratio(0.7))
                    .foregroundStyle(color(point.series))
                    .cornerRadius(2)
            }
            .chartLegend(.hidden)
            .chartXAxis {
                AxisMarks(values: .automatic(desiredCount: 6)) { _ in
                    AxisValueLabel(format: .dateTime.day().month(.abbreviated)).font(TextStyle.footnote).foregroundStyle(Ink.tertiary)
                }
            }
            .chartYAxis {
                AxisMarks(position: .trailing, values: .automatic(desiredCount: 4)) { value in
                    AxisGridLine().foregroundStyle(Ink.line)
                    AxisValueLabel { if let n = value.as(Double.self) { Text(unit(n)).font(TextStyle.footnote).foregroundStyle(Ink.tertiary) } }
                }
            }
            .frame(height: height)
            .accessibilityElement()
            .accessibilityLabel(summary)
            if series.count > 1 { Legend(names: series, color: color) }
        }
    }

    /// What the chart shows, for VoiceOver: each series' total and its worst day.
    private var summary: String {
        series.compactMap { name in
            let mine = points.filter { $0.series == name }
            guard let top = mine.max(by: { $0.value < $1.value }) else { return nil }
            return "\(name): \(unit(mine.map(\.value).reduce(0, +))) in all, most on \(top.week.formatted(.dateTime.day().month(.wide)))"
        }
        .joined(separator: ". ")
    }
}

/// Which colour is which: a small swatch and the name, in slot order.
struct Legend: View {
    let names: [String]
    let color: (String) -> Color

    var body: some View {
        HStack(spacing: 14) {
            ForEach(names, id: \.self) { name in
                HStack(spacing: 6) {
                    RoundedRectangle(cornerRadius: 2).fill(color(name)).frame(width: 9, height: 9)
                    Text(name).font(TextStyle.detail).foregroundStyle(Ink.secondary)
                }
            }
        }
        .accessibilityHidden(true)
    }
}

/// Counts by name as horizontal bars, the largest first: "wrong claim 9".
struct CountBars: View {
    let rows: [(name: String, count: Double)]
    var tone: Color = Series.neutral
    /// Each name starts with its avatar, as Screen Time puts an app's icon before its bar: the name says who, so the
    /// bars stay one colour and suggest no groups.
    var avatars = false

    var body: some View {
        let top = rows.map(\.count).max() ?? 1
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                HStack(spacing: 10) {
                    HStack(spacing: 6) {
                        if avatars { Avatar(name: row.name, size: 16) }
                        Text(row.name).font(TextStyle.callout).foregroundStyle(Ink.secondary).lineLimit(1)
                    }
                    .frame(width: 150, alignment: .leading)
                    GeometryReader { box in
                        RoundedRectangle(cornerRadius: 3, style: .continuous)
                            .fill(tone)
                            .frame(width: max(4, box.size.width * row.count / max(top, 1)))
                    }
                    .frame(height: 10)
                    Text(short(row.count)).font(TextStyle.callout).monospacedDigit().foregroundStyle(Ink.label).frame(width: 44, alignment: .trailing)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel("\(row.name): \(short(row.count))")
            }
        }
    }
}

/// How full a limit is: a grey track with its load, in the waits orange with "Full" once loom holds more back, red
/// only past the limit. The accent stays for what the owner can press.
struct Meter: View {
    let load: Double
    let limit: Double
    /// Whether loom holds more back: it decides, by its own limits, and the meter only shows it.
    let isFull: Bool
    /// What a full meter says: "Full", or "Stopped" for an account loom no longer starts work on.
    var word = "Full"

    var body: some View {
        let share = limit > 0 ? load / limit : 0
        let isOver = share > 1
        HStack(spacing: 8) {
            GeometryReader { box in
                ZStack(alignment: .leading) {
                    Capsule().fill(Ink.fill)
                    Capsule().fill(isOver ? Series.failed : isFull ? Ink.ask : Series.neutral)
                        .frame(width: box.size.width * min(1, share))
                }
            }
            .frame(height: 6)
            .accessibilityHidden(true)
            if isFull || isOver { Text(word).font(TextStyle.caption).foregroundStyle(isOver ? Ink.bad : Ink.ask) }
        }
    }
}

/// A line of a report: what, a quiet second line, and facts on the right. With an action it is a row that answers
/// the pointer.
struct ReportRow<Trailing: View>: View {
    let title: String
    var detail: String?
    var action: (() -> Void)?
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        let line = HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(2)
                if let detail, !detail.isEmpty {
                    Text(detail).font(TextStyle.callout).foregroundStyle(Ink.tertiary).lineLimit(2)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 10) { trailing() }
                .font(TextStyle.callout)
                .foregroundStyle(Ink.secondary)
                .monospacedDigit()
                .fixedSize()
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .frame(minHeight: 38)
        .contentShape(Rectangle())
        if let action {
            Button(action: action) { line }.buttonStyle(.row())
        } else {
            line.accessibilityElement(children: .combine)
        }
    }
}

extension ReportRow where Trailing == EmptyView {
    init(title: String, detail: String? = nil, action: (() -> Void)? = nil) {
        self.init(title: title, detail: detail, action: action) { EmptyView() }
    }
}

extension JSON {
    /// A weekly series as points: `values` against the weeks' start dates.
    static func weekly(_ weeks: [Date], _ values: JSON, _ name: String) -> [WeekPoint] {
        values.array.enumerated().compactMap { index, value in
            guard weeks.indices.contains(index), let number = value.double else { return nil }
            return WeekPoint(week: weeks[index], series: name, value: number)
        }
    }
}
