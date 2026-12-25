import SwiftUI

/// This Mac at a glance, on Today and on Agents: disk against its floor, memory, swap, load, each account's week and
/// the heavy-run slots. Calm, it is one quiet line; once a reading nears its limit, that reading leads in the waits
/// orange (red past the limit) with what to do about it.
struct HealthStrip: View {
    @Bindable var model: TodayModel
    @State private var data: PageData

    /// How often the strip reads the machine again: disk and memory move without anything happening in loom.
    static let every: Duration = .seconds(30)

    init(model: TodayModel) {
        self.model = model
        _data = State(initialValue: PageData(PageRead.health, answered: model))
    }

    var body: some View {
        Group {
            if let value = data.value {
                HealthStripBody(health: MachineHealth(value), sheet: $model.healthSheet)
            }
        }
        .onAppear { data.seed(model) }
        .task(id: model.client != nil) {
            while !Task.isCancelled {
                await data.load(model)
                try? await Task.sleep(for: Self.every)
            }
        }
        // A sheet closed: what it freed or stopped shows at once.
        .onChange(of: model.healthSheet) { _, open in
            if open == nil { Task { await data.load(model) } }
        }
    }
}

/// Which of the strip's sheets is open.
enum HealthSheet: String, Identifiable {
    case clean, idle
    var id: String { rawValue }
}

/// The strip drawn from one reading of the machine; split out so a picture can be drawn from a stand-in answer.
/// Calm, it is one quiet line; once a reading nears its limit it grows into a card that leads with that reading.
struct HealthStripBody: View {
    let health: MachineHealth
    @Binding var sheet: HealthSheet?

    var body: some View {
        if health.level == .calm && health.heavyOK {
            calm
        } else {
            card
        }
    }

    /// One line: a check mark, every reading's value, and a quiet way to free space.
    private var calm: some View {
        HStack(spacing: 8) {
            Image(systemName: "checkmark.circle").font(Glyph.lock).foregroundStyle(Ink.secondary).accessibilityHidden(true)
            Text("This Mac is fine").foregroundStyle(Ink.secondary)
            Text(health.summary).foregroundStyle(Ink.tertiary).monospacedDigit().lineLimit(1).truncationMode(.tail)
                .help(health.readings.map(\.sentence).joined(separator: "\n"))
            Spacer(minLength: 8)
            if health.idle > 0 { idleButton.buttonStyle(.link).controlSize(.small) }
            Button("Free Up Space…") { sheet = .clean }
                .buttonStyle(.link)
                .controlSize(.small)
                .help("See what loom can remove safely, and how much each frees")
        }
        .font(TextStyle.callout)
        .frame(minHeight: 22)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("This Mac is fine. " + health.readings.map(\.sentence).joined(separator: " "))
    }

    private var card: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let worst = health.worst { lead(worst) } else { waiting }
            HStack(alignment: .center, spacing: 12) {
                Wrap(spacing: 4) {
                    ForEach(health.readings.filter { $0.id != health.worst?.id }) { HealthChip(reading: $0) }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                actions
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).fill(fill))
        .overlay(RoundedRectangle(cornerRadius: Radius.card, style: .continuous).strokeBorder(line))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("This Mac’s health: \(health.level.word)")
    }

    private var fill: Color {
        switch health.level {
        case .calm, .near: Ink.askFill
        case .over: Ink.badFill
        }
    }

    private var line: Color { HealthChip.ink(max(health.level, .near)).opacity(0.35) }

    /// The reading that needs a look, said in full.
    private func lead(_ reading: HealthReading) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: HealthChip.symbol(reading.level)).font(Glyph.banner).foregroundStyle(HealthChip.ink(reading.level))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("\(reading.title): \(reading.value)").font(TextStyle.headline).foregroundStyle(Ink.label)
                Text(leadDetail(reading)).font(TextStyle.callout).foregroundStyle(Ink.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(reading.sentence + (health.heavyOK ? "" : " Heavy runs are waiting now."))
    }

    /// loom holds heavy runs back though no reading on the strip is past its limit (the builds' own memory need).
    private var waiting: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: HealthChip.symbol(.over)).font(Glyph.banner).foregroundStyle(Ink.bad).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text("Heavy runs are waiting").font(TextStyle.headline).foregroundStyle(Ink.label)
                Text(health.why).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func leadDetail(_ reading: HealthReading) -> String {
        let limit = reading.limit.prefix(1).uppercased() + reading.limit.dropFirst()
        return health.heavyOK ? "\(limit)." : "\(limit). Heavy runs are waiting now."
    }

    private var idleButton: some View {
        Button("Stop \(health.idle) Idle…") { sheet = .idle }
            .help("loom’s own processes left running with nobody waiting on them")
            .accessibilityLabel("Stop \(plural(health.idle, "idle process", "idle processes"))")
    }

    @ViewBuilder
    private var actions: some View {
        HStack(spacing: 8) {
            if health.idle > 0 { idleButton.buttonStyle(.secondary) }
            let diskShort = (health.disk?.level ?? .calm) > .calm
            Button("Free Up Space…") { sheet = .clean }
                .buttonStyle(diskShort ? .primary : .secondary)
                .help("See what loom can remove safely, and how much each frees")
        }
        .fixedSize()
    }
}

/// One reading: its name and value, an account's week as a small bar, and, once it nears its limit, a mark that says
/// its level by shape as well as colour. Calm readings carry no mark, so nothing on a healthy Mac asks to be looked at.
struct HealthChip: View {
    let reading: HealthReading

    var body: some View {
        HStack(spacing: 5) {
            if reading.level > .calm {
                Image(systemName: Self.symbol(reading.level)).font(Glyph.lock).foregroundStyle(Self.ink(reading.level))
            }
            Text(reading.title).foregroundStyle(Ink.tertiary)
            if reading.id.hasPrefix("account:"), let share = reading.share { WeekBar(share: share, level: reading.level) }
            Text(reading.value).foregroundStyle(reading.level == .calm ? Ink.secondary : Self.ink(reading.level)).monospacedDigit()
        }
        .font(TextStyle.callout)
        .lineLimit(1)
        .padding(.horizontal, 6)
        .padding(.vertical, 3)
        .background(Capsule().fill(reading.level == .calm ? Color.clear : Ink.card))
        .help(reading.sentence)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(reading.sentence)
    }

    static func symbol(_ level: HealthLevel) -> String {
        switch level {
        case .calm: "circle.fill"
        case .near: "exclamationmark.triangle.fill"
        case .over: "exclamationmark.octagon.fill"
        }
    }

    static func ink(_ level: HealthLevel) -> Color {
        switch level {
        case .calm: Ink.ok
        case .near: Ink.ask
        case .over: Ink.bad
        }
    }
}

/// An account's week used, as a short bar: grey while calm, orange near the stop, red at it.
private struct WeekBar: View {
    let share: Double
    let level: HealthLevel

    var body: some View {
        ZStack(alignment: .leading) {
            Capsule().fill(Ink.strongLine)
            Capsule().fill(level == .calm ? Series.neutral : HealthChip.ink(level))
                .frame(width: 34 * min(1, max(0.04, share)))
        }
        .frame(width: 34, height: 5)
        .accessibilityHidden(true)
    }
}
