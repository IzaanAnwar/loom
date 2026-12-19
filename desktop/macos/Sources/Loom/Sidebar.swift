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

/// One agent: a spinner while it works, an orange dot while it waits on you, a ring while it is quiet; its name, and
/// one line on what it waits for or is on, fading out at the end.
private struct AgentRow: View {
    let model: TodayModel
    let session: AgentBoard.LiveSession

    private var isCurrent: Bool {
        model.shell.heading.map { $0 == "agent:\(session.id)" } ?? (model.page == .agent && model.shownAgent == session.id)
    }

    var body: some View {
        Button { model.go(toAgent: session.id) } label: {
            HStack(spacing: 9) {
                AgentMark(name: session.name, state: session.state, minutes: session.minutes, turns: true)
                VStack(alignment: .leading, spacing: 1) {
                    Text(session.name).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1)
                    Text(session.sidebarLine(oldestAsk: oldestAsk, now: .now)).font(TextStyle.detail)
                        .foregroundStyle(waits ? Ink.ask : isCurrent ? Ink.secondary : Ink.tertiary).fadesOut()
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
        .help("\(session.name): \(state). \(session.line)")
        .accessibilityLabel("\(session.name), \(state), \(session.line)")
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

    private var state: String { session.state.phrase(minutes: session.minutes) }
    private var oldestAsk: Date? { model.oldestAsk(from: session.name) }
    private var waits: Bool { oldestAsk != nil || session.state == .waits }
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
    /// A quiet spell shorter than this is a pause between steps, not news.
    static let quietAfter = 30

    /// Its sidebar line: that it waits on you, for as long as its oldest open ask has waited, else what it is on, and
    /// once it has been quiet a while, for how long. `oldestAsk` comes from the asks Today shows, so the two agree.
    func sidebarLine(oldestAsk: Date?, now: Date) -> String {
        if let oldestAsk { return "Waits on you · \(age(oldestAsk, now: now))" }
        let on = work.map { " on \($0.short)" } ?? ""
        switch state {
        case .waits: return "Waits on you · \(age(minutes: minutes))"
        case .working: return work.map { "Working on \($0.short)" } ?? line
        case .quiet, .gone:
            guard minutes >= Self.quietAfter else { return work.map { "On \($0.short)" } ?? line }
            return "Quiet \(age(minutes: minutes))\(on)"
        }
    }
}
