import SwiftUI

/// What `clean` would remove, measured: each item, its size and why it is safe, picked by default. Free runs the
/// picked ones through loom's `clean.apply` and then shows what each really freed.
struct CleanSheet: View {
    let model: TodayModel
    let close: () -> Void
    @State private var data: PageData
    @State private var preview: CleanReport?
    @State private var result: CleanReport?
    @State private var picked: Set<String> = []
    @State private var failed: String?

    init(model: TodayModel, close: @escaping () -> Void) {
        self.model = model
        self.close = close
        _data = State(initialValue: PageData(PageRead.freeable, answered: model))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            header
            Rectangle().fill(Ink.line).frame(height: 1)
            content.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Rectangle().fill(Ink.line).frame(height: 1)
            footer
        }
        .frame(width: HealthSheetSize.width, height: HealthSheetSize.height)
        // Esc closes it in every state, the finished one too, whose only button is Done.
        .closesSheetOnEscape(close)
        .onAppear { show(data.value) }
        .task { await read() }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(result == nil ? "Free up space" : "Space freed").font(TextStyle.heading).foregroundStyle(Ink.label)
                .accessibilityAddTraits(.isHeader)
            Text(result.map(freedLine) ?? "loom lists only what it can prove is safe: merged worktrees with nothing unsaved, build output nothing uses, and caches tools rebuild on demand.")
                .font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
        }
        .padding(20)
    }

    @ViewBuilder
    private var content: some View {
        if let report = result ?? preview {
            if report.items.isEmpty {
                EmptyState.line("Nothing to free right now: no merged worktrees, unused build output or idle caches.")
                    .padding(20)
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(report.items) { item in
                            CleanRow(item: item, isPicked: picked.contains(item.id), done: result != nil) {
                                if picked.contains(item.id) { picked.remove(item.id) } else { picked.insert(item.id) }
                            }
                        }
                    }
                    .padding(.vertical, 6)
                }
            }
        } else if let failed {
            InlineError(reason: failed) {
                self.failed = nil
                await read()
            }
            .padding(20)
        } else {
            VStack(spacing: 10) {
                ProgressView().controlSize(.small)
                Text("Measuring what can go…").font(TextStyle.callout).foregroundStyle(Ink.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .accessibilityElement(children: .combine)
        }
    }

    private var footer: some View {
        HStack(spacing: 10) {
            if result == nil, let preview {
                Text(total(preview)).font(TextStyle.callout).foregroundStyle(Ink.secondary).monospacedDigit()
            }
            Spacer()
            if result == nil {
                Button("Cancel", action: close).buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                ActionButton("Free \(MachineHealth.bytes(Double(selectedBytes)))") { await apply() }
                    .buttonStyle(.primary)
                    .keyboardShortcut(.defaultAction)
                    .off(picked.isEmpty ? "Pick at least one item" : nil)
            } else {
                Button("Done", action: close).buttonStyle(.primary).keyboardShortcut(.defaultAction)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 14)
    }

    private var selectedBytes: Int64 {
        (preview?.items ?? []).filter { picked.contains($0.id) && !$0.atMost }.reduce(0) { $0 + $1.bytes }
    }

    private func total(_ report: CleanReport) -> String {
        let sure = selectedBytes
        let maybe = report.items.filter { picked.contains($0.id) && $0.atMost }.reduce(0) { $0 + $1.bytes }
        let picks = plural(picked.count, "item")
        return maybe > 0 ? "\(picks): at least \(MachineHealth.bytes(Double(sure))), up to \(MachineHealth.bytes(Double(maybe))) more"
                         : "\(picks): \(MachineHealth.bytes(Double(sure)))"
    }

    private func freedLine(_ report: CleanReport) -> String {
        let failed = report.items.filter { $0.error != nil }.count
        let tail = failed > 0 ? " \(plural(failed, "item")) could not be removed; each says why." : ""
        return "loom freed \(MachineHealth.bytes(Double(report.freed))), measured item by item.\(tail)"
    }

    /// Measures again on every open: what was safe a minute ago may not be now.
    private func read() async {
        await data.load(model)
        if let error = data.loadError, preview == nil { failed = error }
        show(data.value)
    }

    private func show(_ value: JSON?) {
        guard let value, result == nil else { return }
        let report = CleanReport(value)
        if report != preview { picked = Set(report.items.filter(\.canGo).map(\.id)) }
        preview = report
    }

    private func apply() async {
        let act = OwnerAct.freeSpace(Array(picked).sorted())
        guard let value = await data.fetch(model, act.operation, act.args) else { return }
        result = CleanReport(value)
        model.notice = act.done
        model.readAgain()
    }
}

/// One item: a box to pick it, what it is, why it is safe, and its size; after a clean, what it freed.
private struct CleanRow: View {
    let item: CleanItem
    let isPicked: Bool
    let done: Bool
    let toggle: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            if !done {
                Toggle(isOn: Binding(get: { isPicked }, set: { _ in toggle() })) { EmptyView() }
                    .toggleStyle(.checkbox)
                    .labelsHidden()
                    .disabled(!item.canGo)
                    .accessibilityLabel("Remove \(item.title)")
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(item.title).font(TextStyle.rowTitle).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.middle)
                Text(item.detail).font(TextStyle.callout).foregroundStyle(item.error == nil ? Ink.tertiary : Ink.bad)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Text(done ? item.freedWords : item.sizeWords).font(TextStyle.callout).monospacedDigit()
                .foregroundStyle(Ink.secondary)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .help(item.what)
        .accessibilityElement(children: .combine)
    }
}

/// A sheet over a page: wide enough for a path and its size on one line.
enum HealthSheetSize {
    static let width: CGFloat = 640
    static let height: CGFloat = 520
}

/// loom's `clean` report.
nonisolated struct CleanReport: Equatable, Sendable {
    let items: [CleanItem]
    let freed: Int64

    init(_ json: JSON) {
        items = json["items"].array.map(CleanItem.init)
        freed = Int64(json["freed_bytes"].double ?? 0)
    }
}

nonisolated struct CleanItem: Identifiable, Equatable, Sendable {
    /// What `clean.apply` names it by.
    let id: String
    let kind: String
    let what: String
    let bytes: Int64
    let atMost: Bool
    let why: String
    let freed: Int64?
    let error: String?
    let skipped: String?

    init(_ json: JSON) {
        kind = json["kind"].text
        what = json["what"].text
        id = json["id"].string ?? what
        bytes = Int64(json["bytes"].double ?? 0)
        atMost = json["at_most"].bool
        why = json["why"].text
        freed = json["freed_bytes"].double.map { Int64($0) }
        error = json["error"].string
        skipped = json["skipped"].string
    }

    /// Neither left alone this time nor failed.
    var canGo: Bool { skipped == nil && error == nil }

    /// A folder by its last part; a cache by its name; build output by the worktree it was built for and where.
    var title: String {
        let last = { (path: Substring) in path.split(separator: "/").last.map(String.init) ?? String(path) }
        switch kind {
        case "worktree": return "Worktree \(last(what[...]))"
        case "build": return "Build folder \(last(what[...]))"
        case "kept": return "No longer safe to remove"
        case "units":
            if what.hasPrefix("shared ") { return "Shared build folder \(last(what.dropFirst(7)))" }
            guard let split = what.range(of: " in ") else { return "Build output \(last(what[...]))" }
            return "Build output of \(last(what[..<split.lowerBound])) (\(last(what[split.upperBound...])))"
        default: return what.prefix(1).uppercased() + what.dropFirst()
        }
    }

    /// Why it is safe, or why it stays. A worktree's reason starts with its branch, whose case is kept.
    var detail: String {
        if let error { return error.prefix(1).uppercased() + error.dropFirst() }
        if let skipped { return kind == "kept" ? skipped.prefix(1).uppercased() + skipped.dropFirst() : "Left alone now: \(skipped)" }
        return kind == "worktree" ? why : why.prefix(1).uppercased() + why.dropFirst()
    }

    var sizeWords: String {
        guard bytes > 0 else { return "—" }
        return atMost ? "up to \(MachineHealth.bytes(Double(bytes)))" : MachineHealth.bytes(Double(bytes))
    }

    var freedWords: String {
        if error != nil || skipped != nil { return "kept" }
        guard let freed else { return "freed" }
        return "freed \(MachineHealth.bytes(Double(freed)))"
    }
}
