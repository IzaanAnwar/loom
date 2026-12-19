import SwiftUI

/// The places; the agents, each with what it waits for or is on; then who this is and Settings at the foot. An opaque
/// column with grey icons and a grey fill on the current row: no accent anywhere in it.
struct SidebarView: View {
    let model: TodayModel

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 1) {
                    ForEach(Destination.places) { place in PlaceRow(model: model, place: place) }
                    if !model.liveSessions.isEmpty {
                        Text("Agents")
                            .font(TextStyle.callout)
                            .foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 8)
                            .padding(.top, 18)
                            .padding(.bottom, 6)
                            .accessibilityAddTraits(.isHeader)
                        ForEach(model.liveSessions) { session in AgentRow(model: model, session: session) }
                    }
                }
                .padding(.horizontal, 10)
                .padding(.bottom, 10)
                .motion(Motion.fold, value: model.liveSessions.map(\.id))
            }
            .scrollIndicators(.never)
            .pinnedHeader { SidebarHead() }
            SidebarFoot(model: model)
        }
        .background(Ink.side)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Sidebar")
    }
}

/// The top of the sidebar: room that drags the window, under the traffic lights and the window's controls.
private struct SidebarHead: View {
    var body: some View {
        WindowDragArea().frame(height: Metrics.bar)
    }
}

/// A place: a grey icon, its name, and how many things wait in it.
private struct PlaceRow: View {
    let model: TodayModel
    let place: Destination

    private var isCurrent: Bool { model.shell.heading.map { $0 == "page:\(place.rawValue)" } ?? (model.page == place) }

    var body: some View {
        Button { model.go(to: place) } label: {
            HStack(spacing: 9) {
                Image(systemName: place.symbol)
                    .font(Glyph.place)
                    .foregroundStyle(Ink.secondary)
                    .frame(width: 18)
                Text(place.title).foregroundStyle(Ink.label)
                Spacer(minLength: 4)
                if let count { Text("\(count)").font(TextStyle.callout).foregroundStyle(Ink.tertiary).monospacedDigit() }
                if place == .today, model.snapshot?.hidden != nil {
                    Image(systemName: "lock.fill").font(Glyph.lock).foregroundStyle(Ink.tertiary)
                        .help("Your decisions are hidden in this window")
                }
            }
            .font(TextStyle.body)
            .padding(.horizontal, 8)
            .frame(height: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isCurrent))
        .accessibilityLabel(count.map { "\(place.title), \($0) \(place == .today ? "need you" : "questions to you")" } ?? place.title)
        .accessibilityAddTraits(isCurrent ? [.isSelected] : [])
    }

    private var count: Int? {
        switch place {
        case .today: model.snapshot?.hidden == nil ? model.snapshot?.needsYouCount.nonZero : nil
        case .room: model.snapshot?.asks.count.nonZero
        default: nil
        }
    }
}

/// One agent: a spinner while it works, an orange dot while it waits on you, a ring while it is quiet, at half strength
/// once it has stopped; its name, and one line on what it waits for or is on, fading out at the end.
private struct AgentRow: View {
    let model: TodayModel
    let session: AgentBoard.LiveSession

    private var isCurrent: Bool {
        model.shell.heading.map { $0 == "agent:\(session.id)" } ?? (model.page == .agent && model.shownAgent == session.id)
    }

    var body: some View {
        let line = session.sidebarLine(oldestAsk: model.oldestAsk(from: session.name), now: .now)
        Button { model.go(toAgent: session.id) } label: {
            HStack(spacing: 9) {
                AgentMark(name: session.name, state: session.state, minutes: session.minutes, turns: true)
                    .opacity(session.endedAt == nil ? 1 : 0.5)
                VStack(alignment: .leading, spacing: 1) {
                    Text(session.name).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                    lineText(line).font(TextStyle.detail).fadesOut()
                }
            }
            .padding(.horizontal, 8)
            .frame(height: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isCurrent))
        .onHover { inside in
            if inside { Task { await PageData.readAhead(model, "session.get", args: AgentPage.args(session.id)) } }
        }
        .help("\(session.name): \(line.spoken)")
        .accessibilityLabel("\(session.name), \(line.spoken)")
        .accessibilityAddTraits(isCurrent ? [.isSelected] : [])
        .contextMenu {
            Button("Open Its Page") { model.showAgent(session.id) }
            Button("Open Its Chat in Room") { model.showSession(session.id) }
            if let ask = session.askID { Button("Show What It Asks") { model.showAsk(ask) } }
            if let work = session.work {
                Button("Open \(work.short)") {
                    model.page = .work
                    model.select(.agent(work.id))
                }
            }
        }
        .transition(.opacity)
    }

    /// What it waits for in secondary and how long in the ask colour, so five waiting agents read apart; any other
    /// line stays grey.
    private func lineText(_ line: AgentBoard.LiveSession.SidebarLine) -> Text {
        let title = Text(line.shown).foregroundStyle(line.age == nil && !isCurrent ? Ink.tertiary : Ink.secondary)
        guard let age = line.age else { return title }
        return Text("\(title) · \(Text(age).foregroundStyle(Ink.ask))")
    }
}

/// Who this is, and Settings.
private struct SidebarFoot: View {
    let model: TodayModel

    var body: some View {
        HStack(spacing: 9) {
            Avatar(name: model.me.name, size: 22)
            Text(model.me.name).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                .help(model.hub.detail ?? model.hub.words)
            Spacer(minLength: 4)
            SettingsLink { Label("Settings", systemImage: "gearshape") }
                .buttonStyle(.icon)
                .help("Settings (⌘,)")
        }
        .padding(.leading, 18)
        .padding(.trailing, 12)
        .frame(height: Metrics.bar)
    }
}

extension Int {
    /// Nil for zero: a count worth showing.
    var nonZero: Int? { self == 0 ? nil : self }
}

extension AgentBoard.LiveSession {
    /// A sidebar line: what the agent waits for or is on, and, while it waits on you, how long its oldest ask has.
    struct SidebarLine: Equatable {
        let title: String
        let age: String?
        /// The agent stopped with this ask still open: it reads the answer when it starts again.
        var isStopped = false

        /// The line as the row shows it.
        var shown: String { isStopped ? "Stopped · \(title)" : title }

        /// The line as one phrase, for the tooltip and VoiceOver.
        var spoken: String { [isStopped ? "Stopped" : nil, title, age.map { "waiting \($0)" }].compactMap { $0 }.joined(separator: ", ") }
    }

    /// Its sidebar line. `oldestAsk` comes from the asks Today shows, so the two agree; quiet is loom's state, never a
    /// threshold of the app's own.
    func sidebarLine(oldestAsk: Date?, now: Date) -> SidebarLine {
        let stopped = endedAt != nil
        if let oldestAsk { return SidebarLine(title: asks, age: age(oldestAsk, now: now), isStopped: stopped) }
        switch state {
        case .waits: return SidebarLine(title: asks, age: age(minutes: minutes), isStopped: stopped)
        case .working: return SidebarLine(title: work.map { "Working on \($0.short)" } ?? line, age: nil)
        case .quiet, .gone: return SidebarLine(title: "Quiet \(age(minutes: minutes))" + (work.map { " on \($0.short)" } ?? ""), age: nil)
        }
    }

    /// What it asks, in loom's words; "Waits on you" when the ask is not its own line.
    private var asks: String { state == .waits ? line : "Waits on you" }

    /// The sessions by the name their asks carry (`Need.asker(_:)`).
    static func byAsker(_ sessions: [Self]) -> [String: Self] {
        Dictionary(sessions.map { (Need.asker($0.name), $0) }) { first, _ in first }
    }

    /// Agents that wait on you first, the longest waiting at the top; the rest keep loom's order.
    static func ordered(_ sessions: [Self], oldestAsk: (String) -> Date?) -> [Self] {
        let waiting = sessions.compactMap { session in oldestAsk(session.name).map { (session, $0) } }
            .sorted { $0.1 < $1.1 }.map(\.0)
        return waiting + sessions.filter { oldestAsk($0.name) == nil }
    }
}
