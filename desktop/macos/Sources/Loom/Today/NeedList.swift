import SwiftUI

/// The asks, one open at a time, and only the one he opens. One loom accepted leaves in two steps: its content fades
/// in 120 ms, then the gap closes over 240 ms and the page under it moves up with it; no other ask opens. A newer
/// change cancels the steps still to come, and the list then shows what is open now. The answer waiting for Undo and
/// an ordinary setting's Apply sheet are the list's own, so every page that shows it has them.
struct NeedList: View {
    let model: TodayModel
    let needs: [Need]
    /// The agent whose page this list is on: its own asks say their age only, not its name again.
    var asker: String?
    /// Called once the last ask has left the list, so the page can close the room it held.
    var onEmptied: () -> Void = {}
    /// What the list draws: the open asks, plus those just answered while they leave.
    @State private var shown: [Need] = []
    @State private var fading: Set<String> = []
    @State private var closing: Set<String> = []
    @State private var leaving: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            SendLaterBar(drafts: model.drafts)
            ForEach(shown) { need in
                VStack(alignment: .leading, spacing: 0) {
                    if let heading = heading(before: need) {
                        Text(heading)
                            .font(TextStyle.caption)
                            .foregroundStyle(Ink.secondary)
                            .padding(.horizontal, 12)
                            .padding(.top, need.id == shown.first?.id ? 4 : 14)
                            .padding(.bottom, 4)
                            .accessibilityAddTraits(.isHeader)
                    }
                    NeedRow(model: model, need: need, showsAsker: !need.isFrom(asker))
                }
                    .opacity(fading.contains(need.id) ? 0 : 1)
                    .frame(height: closing.contains(need.id) ? 0 : nil, alignment: .top)
                    .clipped()
                    .allowsHitTesting(!fading.contains(need.id))
                    .id(need.id)
                    .transition(.reducible(.opacity))
            }
        }
        .onChange(of: needs.map(\.id), initial: true) { _, ids in update(ids) }
        // The button acts on the request it was shown for, so the sheet closing first can't lose it.
        .confirmationDialog(model.drafts.confirming?.choice.confirm?.title ?? "Apply?",
                            isPresented: Binding(get: { model.drafts.confirming != nil },
                                                 set: { if !$0 { model.drafts.confirming = nil } }),
                            presenting: model.drafts.confirming) { pending in
            Button("Apply") { model.drafts.confirmed(pending) }
            Button("Cancel", role: .cancel) {}
        } message: { pending in
            Text(pending.choice.confirm?.message ?? "")
        }
    }

    /// The Needs-you row that holds `ask` back (on hold, its PR not ready, or a chore), shown in place of its card.
    static func holdingRow(_ ask: Ask, in board: TodaySnapshot?) -> JSON? {
        guard let row = board?.needsYouRow(ask.id) else { return nil }
        return ["on_hold", "not_ready"].contains(row["state"].string) || row["section"].string == "do" ? row : nil
    }

    /// Whether `ask` shows as a question: options to pick from and one Send.
    static func asksQuestion(_ ask: Ask, in board: TodaySnapshot?) -> Bool {
        ask.gate == nil && ask.plan == nil && ask.options.count > 1 && !ask.isReadyToMerge && !ask.isChore
            && holdingRow(ask, in: board) == nil
    }

    /// The heading of the section `need` starts, with how many it holds: none inside a section.
    private func heading(before need: Need) -> String? {
        guard let board = model.snapshot, let index = shown.firstIndex(where: { $0.id == need.id }) else { return nil }
        // Prod and security come first under their own heading, whatever their section.
        let group = { (n: Need) in n.isUrgent(in: board) ? "urgent" : n.section(in: board).rawValue }
        if index > 0, group(shown[index - 1]) == group(need) { return nil }
        let count = needs.filter { group($0) == group(need) }.count
        return need.isUrgent(in: board) ? "\(count) with prod or security at stake" : need.section(in: board).heading(count)
    }

    private func update(_ ids: [String]) {
        leaving?.cancel()
        let gone = shown.map(\.id).filter { !ids.contains($0) }
        let next = model.openNeed.map(ids.contains) == true ? model.openNeed : nil
        guard !shown.isEmpty else {
            // The first look: everything is simply there.
            shown = needs
            model.openNeed = next
            return
        }
        guard !gone.isEmpty else {
            withMotion(Motion.fold) {
                shown = needs
                fading = []
                closing = []
                model.openNeed = next
            }
            return
        }
        // Keep each answered ask where it was while it leaves.
        var merged = needs
        for (index, need) in shown.enumerated() where gone.contains(need.id) { merged.insert(need, at: min(index, merged.count)) }
        shown = merged
        withAnimation(Motion.reduced ? Motion.fade : Motion.swap) { fading.formUnion(gone) }
        leaving = Task {
            try? await Task.sleep(for: .seconds(Motion.swapSeconds))
            guard !Task.isCancelled else { return }
            withMotion(Motion.close) {
                closing.formUnion(gone)
                model.openNeed = next
            }
            try? await Task.sleep(for: Motion.settled(Motion.closeSeconds))
            guard !Task.isCancelled else { return }
            shown = needs
            fading.subtract(gone)
            closing.subtract(gone)
            if needs.isEmpty { onEmptied() }
        }
    }
}

/// One ask: who asked, as their avatar, its short name and how long ago. Open, it is a raised card with everything to answer
/// it; the card grows and its contents are revealed as it does.
private struct NeedRow: View {
    let model: TodayModel
    let need: Need
    let showsAsker: Bool

    @State private var isClosing = false
    @State private var closing: Task<Void, Never>?
    /// Whether its answer is built: on a click it comes the frame after the card opens, so the click itself shows in
    /// its own frame, and the whole answer is laid out once, in the frame after.
    @State private var isBuilt: Bool

    init(model: TodayModel, need: Need, showsAsker: Bool) {
        self.model = model
        self.need = need
        self.showsAsker = showsAsker
        _isBuilt = State(initialValue: model.openNeed == need.id)
    }

    private var isOpen: Bool { model.openNeed == need.id }
    private var hasStopped: Bool {
        model.session(named: need.from)?.endedAt != nil
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.group, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            Button {
                withMotion(isOpen ? Motion.shut : Motion.fold) { model.openNeed = isOpen ? nil : need.id }
            } label: {
                HStack(spacing: 11) {
                    Avatar(name: need.from ?? "loom", size: 18)
                    Text(need.short).font(TextStyle.rowTitle).foregroundStyle(Ink.label).fadesOut()
                    // Who asked by name as well as colour: Kai, Kaminari and Kaze share a first letter. An asker that
                    // has stopped says so before the age, quieter: nothing reads the answer until it starts again.
                    let askAge = need.at.map { " · " + age($0) } ?? ""
                    Group {
                        if hasStopped {
                            Text("\(need.from ?? "It") ") + Text("stopped").foregroundStyle(Ink.tertiary) + Text(askAge)
                        } else {
                            Text([showsAsker ? need.from : nil, need.at.map { age($0) }].compactMap { $0 }.joined(separator: " · "))
                        }
                    }
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize()
                    Image(systemName: "chevron.right")
                        .font(Glyph.disclosure)
                        .foregroundStyle(Ink.tertiary)
                        .rotationEffect(.degrees(isOpen ? 90 : 0))
                }
                .padding(.horizontal, 12)
                .frame(height: 42)
                .contentShape(Rectangle())
            }
            .buttonStyle(.row(selected: false))
            .help(need.short)
            .accessibilityLabel("\(need.short), from \(need.from ?? "loom")")
            .accessibilityValue(isOpen ? "open" : "closed")
            .accessibilityHint(isOpen ? "Closes it" : "Opens it to answer")
            // VoiceOver reaches the row's own buttons from its line; each goes as a click does, with its Undo.
            .accessibilityActions {
                if let board = model.snapshot {
                    ForEach(Array(NeedChoice.of(need, in: board).enumerated()), id: \.offset) { _, choice in
                        Button(choice.touchID ? "\(choice.label), with Touch ID" : choice.label) {
                            model.drafts.send(choice, for: need.id)
                        }
                    }
                }
            }
            // Closing, the content stays inside the card, so it moves with it, and fades with the card's own spring as
            // the card closes round it; it leaves the hierarchy once the card has closed.
            if isBuilt && (isOpen || isClosing) {
                content
                    .padding(.leading, 41)
                    .padding(.trailing, 14)
                    .padding(.top, 2)
                    .padding(.bottom, 14)
                    .opacity(isOpen ? 1 : 0)
                    .frame(height: isOpen ? nil : 0, alignment: .top)
                    .transition(.reducible(.opacity))
            }
        }
        // The card moves while an ask above it closes; its frame is resolved first, so content that arrives mid-move is
        // laid out inside the moving card instead of at the place the card is going to.
        .geometryGroup()
        .onChange(of: isOpen) { _, open in
            closing?.cancel()
            if open {
                isClosing = false
                if !isBuilt { afterThisFrame { if isOpen { withMotion(Motion.fold) { isBuilt = true } } } }
                return
            }
            isClosing = true
            closing = Task {
                try? await Task.sleep(for: Motion.settled(Motion.shutSeconds))
                guard !Task.isCancelled else { return }
                isClosing = false
                isBuilt = false
            }
        }
        // The fill and the outline belong to the card that clips: as it grows or closes, they follow its edge.
        .background(shape.fill(Ink.card).opacity(isOpen ? 1 : 0))
        .overlay(shape.strokeBorder(Ink.line).opacity(isOpen ? 1 : 0))
        .clipShape(shape)
    }

    @ViewBuilder
    private var content: some View {
        switch need.kind {
        case .ask(let ask):
            // An ask Needs you holds back (on hold, or its PR not ready) shows why, and only what it allows; a chore
            // shows what to do and its Done, Remind me and Can't (or its Run or Apply).
            if let row = NeedList.holdingRow(ask, in: model.snapshot) {
                NeedsYouCard(row: row, model: model, detail: ask.lead, card: ask.card)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    AskCard(ask: ask, model: model, inList: true)
                    if let row = model.snapshot?.needsYouRow(ask.id) { SameSubject(row: row) }
                }
            }
        case .row(let row): NeedsYouCard(row: row, model: model)
        case .question(let message): QuestionCard(message: message, model: model, inList: true)
        case .review(let review):
            HStack(spacing: 10) {
                if let number = review.number { Text("#\(String(number))").foregroundStyle(Ink.tertiary) }
                if let words = review.ci?.words { Text(words).foregroundStyle(review.ci == .failed ? Ink.bad : Ink.tertiary) }
                Spacer(minLength: 8)
                Link(destination: review.url) { Label("Open the Pull Request", systemImage: "arrow.up.right") }
                    .buttonStyle(.secondary)
            }
            .font(TextStyle.body)
        }
    }
}
