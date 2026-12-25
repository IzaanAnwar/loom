import SwiftUI

/// The check on a picked line or card.
struct PickMark: View {
    var body: some View {
        Image(systemName: "checkmark.circle.fill")
            .font(Glyph.place)
            .foregroundStyle(.white, Ink.accent)
            .accessibilityHidden(true)
    }
}

/// What the owner can do to the items picked on Work, all at once: Cancel, Snooze, Later, and Archive for shared ones.
struct BulkBar: View {
    let model: TodayModel

    private var picked: [String] { model.shell.picks.ordered(model.boardItems.map(\.id)) }
    private var agentIDs: [String] {
        let open = Set(model.agentItems.filter(\.isOpen).map(\.id))
        return picked.filter(open.contains)
    }
    private var sharedIDs: [String] {
        let shared = Set(model.sharedItems.filter { !$0.isArchived }.map(\.id))
        return picked.filter(shared.contains)
    }

    /// loom takes at most this many items in one act.
    static let most = 50

    var body: some View {
        HStack(spacing: 8) {
            Text("\(plural(picked.count, "item")) picked").font(TextStyle.headline).foregroundStyle(Ink.label).monospacedDigit()
            Spacer(minLength: 12)
            if picked.count > Self.most {
                Text("Pick \(Self.most) or fewer to act on them").font(TextStyle.detail).foregroundStyle(Ink.secondary)
            } else {
                levers
            }
            Button("Clear") { model.shell.picks.clear() }
                .keyboardShortcut(.cancelAction)
                .help("Drop the picks (Esc)")
        }
        .buttonStyle(.secondary)
        .controlSize(.small)
        .padding(.horizontal, 14)
        .padding(.vertical, 9)
        .background(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).fill(Ink.card).elevation(.raised))
        .overlay(RoundedRectangle(cornerRadius: Radius.group, style: .continuous).strokeBorder(Ink.line))
        .frame(maxWidth: 640)
        .padding(.bottom, 16)
        .padding(.horizontal, 22)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Acts on \(plural(picked.count, "picked item"))")
    }

    @ViewBuilder private var levers: some View {
        if !agentIDs.isEmpty {
            Button("Cancel…", role: .destructive) { model.shell.itemSheet = .cancel(agentIDs) }
                .help("Cancel each with one reason")
            Menu("Snooze") {
                ForEach(SnoozeDay.choices(from: .now, calendar: .current), id: \.title) { choice in
                    Button(choice.title) { Task { await bulk(.snooze(agentIDs, until: choice.day)) } }
                }
                Divider()
                Button("Pick a Day…") { model.shell.itemSheet = .snooze(agentIDs) }
            }
            .fixedSize()
            .help("Out of Today and the Stale list until a day")
            ActionButton("Later", help: "Plan each for Later") { await bulk(.plan(agentIDs, for: .later)) }
        }
        if !sharedIDs.isEmpty {
            ActionButton("Archive", help: "Archive each shared item") { await bulk(.archive(sharedIDs)) }
        }
    }

    private func bulk(_ act: OwnerAct) async {
        if await model.performBulk(act) { model.shell.picks.clear() }
    }
}

/// A new item for the agents: what should be different, in which repo, of what kind, and when.
struct NewLocalItemView: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var draft = LocalDraft()
    @FocusState private var focused: Bool

    private var repos: [String] { Array(Set(model.agentItems.compactMap(\.repo))).sorted() }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("New Item").font(TextStyle.heading).foregroundStyle(Ink.label).padding([.horizontal, .top], 20)
                .accessibilityAddTraits(.isHeader)
            Form {
                Section {
                    TextField("Title", text: $draft.title, prompt: Text("What should be different when it’s done")).focused($focused)
                    TextField("Description", text: $draft.body, prompt: Text("Why it matters, and how you’ll know it works"), axis: .vertical)
                        .lineLimit(3...8)
                }
                Section {
                    Picker("Plan", selection: $draft.lane) {
                        ForEach(Lane.allCases) { lane in Text(lane.title).tag(lane) }
                    }
                    .pickerStyle(.segmented)
                    Picker("Repo", selection: $draft.repo) {
                        Text("None yet").tag(String?.none)
                        ForEach(repos, id: \.self) { repo in Text(model.repoNames[repo] ?? repo).tag(Optional(repo)) }
                    }
                    Picker("Kind", selection: $draft.kind) {
                        ForEach(LocalDraft.kinds, id: \.self) { kind in Text(kind.sentence).tag(kind) }
                    }
                    Picker("Priority", selection: $draft.priority) {
                        ForEach(LocalDraft.priorities, id: \.self) { priority in Text(priority.sentence).tag(priority) }
                    }
                }
            }
            .formStyle(.grouped)
            .fixedSize(horizontal: false, vertical: true)
            HStack {
                Text(draft.repo == nil ? "Without a repo, a builder can’t start on it yet." : "")
                    .font(TextStyle.detail).foregroundStyle(Ink.secondary)
                Spacer()
                Button("Cancel", role: .cancel) { dismiss() }.keyboardShortcut(.cancelAction)
                ActionButton("Create") {
                    if await model.perform(.newItem(draft)) { dismiss() }
                }
                .keyboardShortcut(.defaultAction)
                .off(draft.title.trimmed.isEmpty ? "Give it a title first" : nil)
            }
            .padding([.horizontal, .bottom], 20)
        }
        .frame(width: Metrics.sheet)
        .onAppear {
            focused = true
            draft.repo = model.shell.space.flatMap { space in repos.first { $0 == space.key || $0 == space.name } }
        }
    }
}
