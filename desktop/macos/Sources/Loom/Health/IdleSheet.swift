import SwiftUI

/// loom's own processes left running with nobody waiting on them: heavy runs, proofs and waits whose caller is gone,
/// with what runs under each. Stop ends only these, read again by loom right before; nothing loom didn't start.
struct IdleSheet: View {
    let model: TodayModel
    let close: () -> Void
    @State private var data: PageData
    @State private var picked: Set<Int> = []
    @State private var stopped: IdleResult?

    init(model: TodayModel, close: @escaping () -> Void) {
        self.model = model
        self.close = close
        _data = State(initialValue: PageData(PageRead.idle, answered: model))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                Text("Stop idle processes").font(TextStyle.heading).foregroundStyle(Ink.label).accessibilityAddTraits(.isHeader)
                Text("Only loom’s own heavy runs, proofs and waits whose caller is gone, running half an hour or more. loom never stops a process it didn’t start.")
                    .font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            .padding(20)
            Rectangle().fill(Ink.line).frame(height: 1)
            content.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Rectangle().fill(Ink.line).frame(height: 1)
            footer
        }
        .frame(width: HealthSheetSize.width, height: HealthSheetSize.height)
        // Esc closes it in every state, the finished one too, whose only button is Done.
        .closesSheetOnEscape(close)
        .onAppear { picked = Set(rows.map(\.pid)) }
        .task {
            await data.load(model)
            picked = Set(rows.map(\.pid))
        }
    }

    private var rows: [IdleProcess] { (data.value?.array ?? []).map(IdleProcess.init) }

    @ViewBuilder
    private var content: some View {
        if let stopped {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    if !stopped.stopped.isEmpty {
                        Label("Stopped \(stopped.stopped.map { "pid \($0)" }.joined(separator: ", "))", systemImage: "checkmark.circle.fill")
                            .foregroundStyle(Ink.label)
                    }
                    ForEach(stopped.kept, id: \.pid) { kept in
                        Label("Kept pid \(kept.pid): \(kept.why)", systemImage: "minus.circle").foregroundStyle(Ink.secondary)
                    }
                }
                .font(TextStyle.body)
                .padding(20)
            }
        } else if data.value == nil {
            if let error = data.loadError { InlineError(reason: error) { await data.load(model) }.padding(20) } else { LoadingMark() }
        } else if rows.isEmpty {
            EmptyState(symbol: "checkmark.circle", title: "Nothing idle",
                       detail: "No heavy run, proof or wait of loom’s is left running without its caller.")
        } else {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(rows) { row in IdleRow(process: row, isPicked: picked.contains(row.pid)) { toggle(row.pid) } }
                }
                .padding(.vertical, 6)
            }
        }
    }

    private var footer: some View {
        HStack(spacing: 10) {
            Spacer()
            if stopped == nil {
                Button("Cancel", action: close).buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                ActionButton("Stop \(plural(picked.count, "Process", "Processes"))") { await stop() }
                    .buttonStyle(.primary)
                    .keyboardShortcut(.defaultAction)
                    .off(picked.isEmpty ? "Pick at least one process" : nil)
            } else {
                Button("Done", action: close).buttonStyle(.primary).keyboardShortcut(.defaultAction)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 14)
    }

    private func toggle(_ pid: Int) {
        if picked.contains(pid) { picked.remove(pid) } else { picked.insert(pid) }
    }

    private func stop() async {
        let act = OwnerAct.stopIdle(picked.sorted())
        guard let value = await data.fetch(model, act.operation, act.args) else { return }
        stopped = IdleResult(value)
        model.notice = act.done
        model.readAgain()
    }
}

private struct IdleRow: View {
    let process: IdleProcess
    let isPicked: Bool
    let toggle: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Toggle(isOn: Binding(get: { isPicked }, set: { _ in toggle() })) { EmptyView() }
                .toggleStyle(.checkbox)
                .labelsHidden()
                .accessibilityLabel("Stop \(process.kind) pid \(process.pid)")
            VStack(alignment: .leading, spacing: 3) {
                Text(process.kind.prefix(1).uppercased() + process.kind.dropFirst() + " · pid \(process.pid)")
                    .font(TextStyle.rowTitle).foregroundStyle(Ink.label)
                Text(process.command).font(TextStyle.code).foregroundStyle(Ink.secondary).lineLimit(1).truncationMode(.middle)
                    .textSelection(.enabled)
                Text(process.detail).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .accessibilityElement(children: .combine)
    }
}

/// One of `idle.list`'s rows.
nonisolated struct IdleProcess: Identifiable, Equatable, Sendable {
    let pid: Int
    let kind: String
    let command: String
    let running: Double
    let rss: Double
    let children: Int

    var id: Int { pid }

    init(_ json: JSON) {
        pid = json["pid"].int ?? 0
        kind = json["kind"].text
        command = json["command"].text
        running = json["running_secs"].double ?? 0
        rss = json["rss_bytes"].double ?? 0
        children = json["children"].array.count
    }

    /// "Its caller is gone · running 2.5h · 1.2 GB · 3 processes under it".
    var detail: String {
        var parts = ["Its caller is gone", "running \(hours(running / 3600))", MachineHealth.bytes(rss)]
        if children > 0 { parts.append("\(plural(children, "process", "processes")) under it stop with it") }
        return parts.joined(separator: " · ")
    }
}

/// `idle.stop`'s answer.
nonisolated struct IdleResult: Equatable, Sendable {
    struct Kept: Equatable, Sendable {
        let pid: Int
        let why: String
    }

    let stopped: [Int]
    let kept: [Kept]

    init(_ json: JSON) {
        stopped = json["stopped"].array.compactMap(\.int)
        kept = json["kept"].array.map { Kept(pid: $0["pid"].int ?? 0, why: $0["why"].text) }
    }
}
