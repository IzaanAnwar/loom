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
            .keyList(rows, current: current, label: "Places and agents", holdsKeys: Bindable(model.shell).keysInSidebar,
                     forward: enterPage, pick: go, open: { _ in enterPage() })
            .pinnedHeader { SidebarHead() }
            SidebarFoot(model: model)
        }
        .background(Ink.side)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Sidebar")
    }

    /// The rows the arrow keys step through, in order: the places, then the agents.
    private var rows: [String] {
        Destination.places.map { "page:\($0.rawValue)" } + model.liveSessions.map { "agent:\($0.id)" }
    }

    private var current: String? {
        model.shell.heading ?? (model.page == .agent ? model.shownAgent.map { "agent:\($0)" } : "page:\(model.page.rawValue)")
    }

    /// Return or →: the keyboard moves into the page the sidebar opened.
    private func enterPage() {
        model.shell.pageKeys += 1
    }

    private func go(_ row: String) {
        if row.hasPrefix("agent:") {
            model.go(toAgent: String(row.dropFirst("agent:".count)))
        } else if let place = Destination(rawValue: String(row.dropFirst("page:".count))) {
            model.go(to: place)
        }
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
                if let count { Text("\(count)").font(TextStyle.callout).foregroundStyle(Ink.quiet(selected: isCurrent)).monospacedDigit() }
                if place == .today, model.snapshot?.hidden != nil {
                    Image(systemName: "lock.fill").font(Glyph.lock).foregroundStyle(Ink.quiet(selected: isCurrent))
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
                AgentMark(name: session.name, state: session.state, minutes: session.minutes, turns: true,
                          isStopped: session.endedAt != nil)
                VStack(alignment: .leading, spacing: 1) {
                    Text(session.name).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                    LineTwo(line: line, isCurrent: isCurrent, isResting: session.isResting).font(TextStyle.detail)
                }
            }
            .padding(.horizontal, 8)
            .frame(height: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isCurrent))
        .onHover { inside in
            if inside { Task { await PageData.readAhead(model, .sessionGet, args: AgentPage.args(session.id)) } }
        }
        .help("\(session.name): \(line.spoken)")
        .accessibilityLabel("\(session.name)\(session.isResting ? ", resting" : ""), \(line.spoken)")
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
            Divider()
            if session.endedAt == nil {
                if session.isResting {
                    Button("Wake") { Task { await model.perform(.wake(session: session.id, name: session.name)) } }
                } else {
                    Button("Rest") { Task { await model.perform(.rest(session: session.id, name: session.name)) } }
                }
                Button("Stop…", role: .destructive) { model.askToStop(session: session.id, name: session.name) }
            } else {
                Button("Resume in a Terminal Tab") { Task { await model.resume(session: session.id, name: session.name) } }
            }
        }
        .transition(.opacity)
    }
}

/// What an agent waits for or is on, then how long it has waited in the ask colour: the title gives way, the age never
/// does, so five waiting agents read apart.
private struct LineTwo: View {
    let line: AgentBoard.LiveSession.SidebarLine
    let isCurrent: Bool
    var isResting = false

    var body: some View {
        HStack(spacing: 0) {
            if line.isStopped { Text("Stopped · ").foregroundStyle(Ink.quiet(selected: isCurrent)) }
            else if isResting { Text("Resting · ").foregroundStyle(Ink.quiet(selected: isCurrent)) }
            Text(line.title)
                .foregroundStyle(line.age == nil && !isCurrent ? Ink.tertiary : Ink.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
            if let age = line.age {
                Text(" · \(age)").foregroundStyle(Ink.ask).fixedSize().layoutPriority(1)
            }
        }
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

    /// Its sidebar line: its oldest open ask, which comes from the asks Today shows so the two agree; else the item it
    /// is on, or how long loom has found it quiet. Quiet is loom's state, never a threshold of the app's own.
    func sidebarLine(oldestAsk: Need.Open?, now: Date) -> SidebarLine {
        let stopped = endedAt != nil
        if let oldestAsk { return SidebarLine(title: oldestAsk.title, age: age(oldestAsk.at, now: now), isStopped: stopped) }
        switch state {
        case .waits: return SidebarLine(title: line, age: age(minutes: minutes), isStopped: stopped)
        case _ where stopped: return SidebarLine(title: work?.short ?? line, age: nil, isStopped: true)
        case .working: return SidebarLine(title: work?.short ?? line, age: nil)
        case .quiet, .gone: return SidebarLine(title: "Quiet \(age(minutes: minutes))", age: nil)
        }
    }

    /// The sessions by the name their asks carry (`Need.asker(_:)`).
    static func byAsker(_ sessions: [Self]) -> [String: Self] {
        Dictionary(sessions.map { (Need.asker($0.name), $0) }) { first, _ in first }
    }

    /// In need order: agents that wait on you, the longest waiting first (by its oldest ask, else since it began to
    /// wait); then those at work, then the quiet, each the most recently active first; stopped ones last. Ties keep
    /// loom's order.
    static func ordered(_ sessions: [Self], now: Date = Date(), oldestAsk: (String) -> Date?) -> [Self] {
        func key(_ session: Self) -> (rank: Int, since: Double) {
            if let asked = oldestAsk(session.name) { return (0, asked.timeIntervalSinceReferenceDate) }
            if session.endedAt != nil { return (3, 0) }
            if session.state == .waits {
                return (0, now.addingTimeInterval(-60 * Double(session.minutes)).timeIntervalSinceReferenceDate)
            }
            return (session.state == .working ? 1 : 2, Double(session.minutes))
        }
        return sessions.enumerated().sorted { a, b in
            let (x, y) = (key(a.element), key(b.element))
            return x.rank != y.rank ? x.rank < y.rank : x.since != y.since ? x.since < y.since : a.offset < b.offset
        }.map(\.element)
    }
}
