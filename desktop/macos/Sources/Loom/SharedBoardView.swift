// Drop targeting adapted from OpenBoard's board (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct SharedBoardView: View {
    let model: TodayModel
    @State private var layout = Layout.kanban
    @State private var horizon = "now"

    private enum Layout: String, CaseIterable { case kanban = "Board"; case list = "List" }

    private let stages = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod", "cancelled"]

    private var visible: [SharedCard] {
        model.shared.filter { $0.horizon == horizon }.sorted { ($0.rank, $0.id) < ($1.rank, $1.id) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Picker("Planning", selection: $horizon) {
                    Text("Now").tag("now")
                    Text("Next").tag("next")
                    Text("Later").tag("later")
                }
                .pickerStyle(.segmented)
                .frame(maxWidth: 250)
                Spacer()
                Picker("Layout", selection: $layout) {
                    ForEach(Layout.allCases, id: \.self) { Text($0.rawValue) }
                }
                .labelsHidden()
                .pickerStyle(.segmented)
                .frame(width: 145)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            Divider()
            if let error = model.sharedError {
                Text(error).foregroundStyle(.secondary).padding()
            }
            if visible.isEmpty {
                ContentUnavailableView {
                    Label("No shared items", systemImage: "square.grid.2x2")
                } description: {
                    Text("Nothing is planned for \(horizon) yet.")
                } actions: {
                    Button("New shared item") { model.create = true }.buttonStyle(.borderedProminent)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if layout == .list {
                List(visible) { item in row(item) }
            } else {
                ScrollView(.horizontal) {
                    HStack(alignment: .top, spacing: 12) {
                        ForEach(stages, id: \.self) { stage in
                            column(stage.words.capitalized, visible.filter { $0.isOpen && $0.stage == stage })
                        }
                        let closed = visible.filter { !$0.isOpen }
                        if !closed.isEmpty { column("Closed", closed) }
                    }
                    .padding(16)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .navigationTitle("Shared board")
        .task {
            while !Task.isCancelled {
                await model.reloadShared()
                try? await Task.sleep(for: .seconds(2))
            }
        }
    }

    private func column(_ title: String, _ cards: [SharedCard]) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Text(title).font(.subheadline.weight(.semibold))
            ScrollView {
                LazyVStack(spacing: 6) {
                    ForEach(cards) { card in row(card) }
                }
            }
        }
        .padding(12)
        .frame(width: 210)
        .background(.quaternary.opacity(0.3), in: RoundedRectangle(cornerRadius: 12))
    }

    private func row(_ item: SharedCard) -> some View {
        Button { model.select(.shared(item.id)) } label: {
            VStack(alignment: .leading, spacing: 4) {
                Text(item.title).font(.body.weight(.medium))
                HStack(spacing: 6) {
                    if let ended = item.ended {
                        Text(ended.capitalized).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    } else if layout == .list {
                        Text(item.stage.words).font(.caption).foregroundStyle(.secondary)
                    }
                    if let assignee = item.assignee { Text(assignee).font(.caption).foregroundStyle(.secondary) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(8)
        .background(.background, in: RoundedRectangle(cornerRadius: 8))
        .draggable(item.id)
        .dropDestination(for: String.self) { ids, _ in
            guard let first = ids.first, model.shared.contains(where: { $0.id == first }), first != item.id else { return false }
            Task { await model.order(first, before: item.id, horizon: item.horizon) }
            return true
        }
        .contextMenu {
            ShareLink(item: item.link)
            Menu("Plan for") {
                ForEach(["now", "next", "later"], id: \.self) { horizon in
                    Button(horizon.capitalized) { Task { await model.order(item.id, before: nil, horizon: horizon) } }
                }
            }
        }
    }
}
