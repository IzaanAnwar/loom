import SwiftUI

/// One agent: what it is on, what waits on you from it, its items, and what you said to each other, with a field to
/// message it.
struct AgentPage: View {
    let model: TodayModel
    let id: String
    @State private var data: PageData
    @State private var draft = ""
    /// The last messages between the owner and this agent, made once per answer from loom.
    @State private var messages: [RoomPost] = []
    @State private var renaming = false
    /// Its helpers, from `agents.list`.
    @State private var helpers = PageData(.agentsList)

    init(model: TodayModel, id: String) {
        self.model = model
        self.id = id
        _data = State(initialValue: PageData(.sessionGet, args: Self.args(id), answered: model))
    }

    /// The page's question to loom, which the sidebar also asks ahead while the pointer rests on an agent, so the page
    /// draws whole in the click's frame.
    static func args(_ id: String) -> JSON { ["id": .string(id)] }

    private var session: AgentBoard.LiveSession? { model.liveSessions.first { $0.id == id } }

    /// When a message reaches the agent, as its state says: a quiet one promises no minute it can't keep.
    static func readsIt(_ session: AgentBoard.LiveSession) -> String {
        if session.endedAt != nil { return "\(session.name) has stopped: it reads this when it starts again." }
        if session.state == .quiet || session.state == .gone { return "\(session.name) is quiet. It reads this when it next runs." }
        return "\(session.name) reads it after its next step, usually within a minute."
    }

    var body: some View {
        // A live agent's page says its name once, over its headline; the bar names only a page that has no agent head.
        PageFrame(title: session == nil ? data.value?["session"]["name"].string ?? "Agent" : "") { page }
            .onChange(of: data.revision, initial: true) {
                guard let session else { return messages = [] }
                messages = (data.value?["messages"].array ?? []).filter { isBetween($0, session) }.suffix(20).map(RoomPost.init)
            }
    }

    private var page: some View {
        Group {
            if let session {
                ScrollView {
                    content(Who(session: session)).pageColumn()
                }
                .pageScroll()
                // The page fades out over its last 24 pt above the message field.
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom).frame(height: 24)
                    }
                }
                // An inset, not an overlay: the scroll view would sit above an overlay and take its clicks.
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    Composer(placeholder: "Message \(session.name)", draft: $draft, hint: Self.readsIt(session)) {
                        await data.act(model, .sessionMessage, ["id": .string(id), "text": .string(draft.trimmed)], done: "Sent to \(session.name)")
                    } extra: {
                        EmptyView()
                    }
                    .background(Ink.window)
                }
            } else if let record = data.value?["session"], record["name"].string != nil {
                ScrollView { content(Who(record: record)).pageColumn() }.pageScroll()
            } else {
                EmptyState(symbol: "person", title: "This agent has stopped",
                           detail: "It is no longer running and nothing of it waits on you.") {
                    Button("Open Today") { model.page = .today }.buttonStyle(.secondary)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        // An item named in a message opens in the panel beside the page.
        .environment(\.openItem) { id in model.select(.agent(id)) }
        .keepsFresh(data, model, every: 4, key: id)
        .keepsFresh(helpers, model, every: 6, key: "helpers")
    }

    /// The page for a listed agent and for a stopped one alike: what it waits on you for, what it is or was on, and
    /// what you said to each other; a stopped one ends with the last thing it said.
    @ViewBuilder
    private func content(_ who: Who) -> some View {
        let asks = model.snapshot.map(Need.all)?.filter { $0.isFrom(who.name) } ?? []
        let items = model.agentItems.filter { $0.health?.session == who.name || $0.id == who.workID }
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 8) {
                if renaming {
                    TitleField(title: who.name, font: TextStyle.callout) { name in
                        renaming = false
                        guard let name = name?.trimmed, !name.isEmpty, name != who.name else { return }
                        Task { await data.perform(.rename(session: id, to: name), model) }
                    }
                    .padding(.bottom, 8)
                } else {
                    AgentByline(who: who)
                }
                Spacer(minLength: 8)
                SessionControls(model: model, id: id, name: who.name, isRunning: who.stoppedAt == nil && !who.isRecord,
                                isResting: session?.isResting == true,
                                resume: who.stoppedAt != nil || who.isRecord ? .ready : .none,
                                doing: who.workShort ?? items.first?.short)
                Menu {
                    Button("Rename…") { renaming = true }
                    Button("Copy Session ID") { Pasteboard.copy(id) }
                } label: {
                    Label("More actions for \(who.name)", systemImage: "ellipsis")
                }
                .menuStyle(.button)
                .buttonStyle(.icon)
                .menuIndicator(.hidden)
                .fixedSize()
                .help("Rename and copy")
                .padding(.top, -2)
            }
            let title = who.workShort ?? items.first?.short ?? asks.first?.short
            PageHeadline(title: title ?? "Not on an item", lead: [items.isEmpty ? nil : plural(items.count, "item"),
                                                                 asks.isEmpty ? nil : "\(plural(asks.count, "ask")) for you"]
                             .compactMap { $0 }.joined(separator: " · ").nilIfEmpty,
                         titleInk: title == nil ? Ink.tertiary : Ink.label, lines: 2)
            if !asks.isEmpty {
                SectionLabel("Waits on you", top: 0)
                NeedList(model: model, needs: asks, asker: who.name)
            }
            if !items.isEmpty {
                ItemSection(model: model, title: who.stoppedAt == nil ? "Working on" : "Was working on", items: items, none: "",
                            showsAgent: false)
            }
            // In the order they started, so a change of state never moves a Stop button.
            let mine = AgentRoster.byStart((helpers.value?.array ?? []).filter { $0["session_id"].string == id && $0["kind"].string != "session" },
                                           key: "id")
            if !mine.isEmpty {
                SectionLabel("Helpers", count: mine.count)
                ForEach(mine, id: \.["id"]) { run in AgentHelperLine(model: model, run: run).padding(.leading, -20) }
            }
            if let held = data.value, !SessionHolds(held).isEmpty {
                HoldsSection(model: model, data: data, holds: SessionHolds(held))
            }
            if who.isRecord, let last = lastWords(of: who) {
                SectionLabel("Its last message")
                RoomBubble(post: RoomPost(last), me: model.me)
                if let ending = who.ending { Text(ending).font(TextStyle.detail).foregroundStyle(Ink.tertiary).padding(.top, 6) }
            } else if !messages.isEmpty {
                // Read after the click when nothing was read ahead: it comes in below the rest and moves nothing.
                VStack(alignment: .leading, spacing: 0) {
                    SectionLabel("Messages")
                    ForEach(messages) { message in RoomBubble(post: message, me: model.me) }
                }
                .transition(.opacity.animation(Motion.swap))
            }
        }
    }

    private func lastWords(of who: Who) -> JSON? {
        (data.value?["messages"].array ?? []).last { $0["from_name"].string == who.name || $0["from_session"].string == id }
    }

    /// Only what this agent said and what was said to it; the room's broadcasts stay in Room.
    private func isBetween(_ message: JSON, _ session: AgentBoard.LiveSession) -> Bool {
        let names = [session.id, session.name]
        return names.contains(message["from_session"].string ?? "") || message["from_name"].string == session.name
            || names.contains(message["to"].string ?? "")
    }
}

/// Who an agent page is about: the sidebar's session while loom lists it, else the session's own record.
private struct Who {
    let name: String
    let state: SessionState
    let minutes: Int
    let stoppedAt: Date?
    var workID: String?
    var workShort: String?
    /// From the record: a session loom no longer lists, so the page shows the last thing it said.
    var isRecord = false
    /// How its session ended, in words, when the record says.
    var ending: String?

    init(session: AgentBoard.LiveSession) {
        (name, state, minutes, stoppedAt) = (session.name, session.state, session.minutes, session.endedAt?.loomDate)
        (workID, workShort) = (session.work?.id, session.work?.short)
    }

    init(record: JSON) {
        (name, state, minutes) = (record["name"].text, .gone, 0)
        stoppedAt = record["ended_at"].date ?? record["last_seen_at"].date
        isRecord = true
        ending = record["end_reason"].string.map(Self.ending)
    }

    /// loom's end reasons as the web board says them.
    static func ending(_ reason: String) -> String {
        switch reason {
        case "prompt_input_exit": "It closed its session."
        case "clear": "Its session was cleared."
        case "logout": "Its account logged out."
        default: "Its session ended."
        }
    }
}

/// Over an agent's headline: its small mark, its name and how it is doing, "Kaze · working", "Kaminari · stopped 15h".
private struct AgentByline: View {
    let who: Who

    private var words: String { who.stoppedAt.map { "stopped \(age($0))" } ?? who.state.phrase(minutes: who.minutes) }

    var body: some View {
        HStack(spacing: 7) {
            AgentMark(name: who.name, state: who.state, minutes: who.minutes, size: 18, turns: true, isStopped: who.stoppedAt != nil)
            Text("\(Text(who.name).foregroundStyle(Ink.label)) · \(words)").font(TextStyle.callout).foregroundStyle(Ink.secondary)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(who.name), \(words)")
        .accessibilityAddTraits(.isHeader)
        .padding(.bottom, 8)
    }
}

/// What a session holds that others wait on: its claims on PRs, items and branches, and its areas in repos.
struct SessionHolds {
    let claims: [JSON]
    let areas: [JSON]

    /// From `session.get`, or `coord.get` for every session at once.
    init(_ answer: JSON) {
        claims = answer["claims"].array
        areas = answer["areas"].array
    }

    var isEmpty: Bool { claims.isEmpty && areas.isEmpty }

    /// A claim as the owner reads it: the PR's number, the item's short name, the branch's name.
    static func claimTitle(_ claim: JSON, named: (String) -> String = { $0 }) -> String {
        let target = claim["target"].text
        switch claim["kind"].string {
        case "pr": return URL(string: target).map { "Pull request #\($0.lastPathComponent)" } ?? target
        case "work": return named(target)
        default: return "Branch \(target)"
        }
    }

    /// An area: its repo, and the files it covers when not the whole repo.
    static func areaTitle(_ area: JSON) -> String {
        [area["repo"].text, area["glob"].string].compactMap { $0 }.joined(separator: " · ")
    }

    static func releaseClaim(_ claim: JSON) -> OwnerAct { .release(claim: claim["kind"].text, claim["target"].text) }
    static func releaseArea(_ area: JSON) -> OwnerAct { .release(area: area["repo"].text, glob: area["glob"].string) }
}

/// A session's holds, each with Release: freeing one lets another session take it up.
struct HoldsSection: View {
    let model: TodayModel
    /// The page the holds come from, read again once one is released.
    let data: PageData
    let holds: SessionHolds
    /// Coordination names who holds each; a session's own page does not need to.
    var namesHolder = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SectionLabel("Holds", count: holds.claims.count + holds.areas.count)
            ForEach(Array(holds.claims.enumerated()), id: \.offset) { _, claim in
                ReportRow(title: SessionHolds.claimTitle(claim) { id in model.agents.first { $0.id == id }?.short ?? id }, detail: detail(claim, since: claim["claimed_at"])) {
                    release { await data.perform(SessionHolds.releaseClaim(claim), model) }
                }
            }
            ForEach(Array(holds.areas.enumerated()), id: \.offset) { _, area in
                let lapses = area["live"].bool ? nil : "lapses soon"
                ReportRow(title: SessionHolds.areaTitle(area), detail: [detail(area, since: area["claimed_at"]), lapses]
                    .compactMap { $0 }.joined(separator: " · ")) {
                    release { await data.perform(SessionHolds.releaseArea(area), model) }
                }
            }
        }
    }

    private func detail(_ hold: JSON, since: JSON) -> String? {
        let when = since.date.map { "held for \(age($0))" }
        let who = namesHolder ? hold["session_name"].string.map { PlainWords.session($0) } : nil
        return [who, when].compactMap { $0 }.joined(separator: " · ").nilIfEmpty
    }

    private func release(_ action: @escaping () async -> Void) -> some View {
        ActionButton("Release", help: "Frees it, so another session can take it", action: action).buttonStyle(.aside)
    }
}
