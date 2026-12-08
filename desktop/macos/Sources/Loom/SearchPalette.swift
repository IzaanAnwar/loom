// Search and keyboard interaction adapted from OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

struct SearchPalette: View {
    let model: TodayModel
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    @State private var highlighted = 0
    @FocusState private var focused: Bool

    private struct Entry {
        let title: String
        let symbol: String
        let activate: () -> Void
    }

    private var results: [Entry] {
        let commands = [
            Entry(title: "Today", symbol: "sun.max") { model.page = .today },
            Entry(title: "New shared item", symbol: "plus") {
                Task { @MainActor in
                    try? await Task.sleep(for: .milliseconds(230))
                    model.create = true
                }
            },
            Entry(title: "Shared board", symbol: "square.grid.2x2") { model.page = .shared },
            Entry(title: "Agent board", symbol: "cpu") { model.page = .agent },
        ]
        let cards = model.shared.map { item in
            Entry(title: "\(item.title) · \(item.id)", symbol: "rectangle") { model.select(.shared(item.id)) }
        } + model.agents.map { item in
            Entry(title: "\(item.title) · \(item.id)", symbol: "cpu") { model.select(.agent(item.id)) }
        }
        let all = commands + cards
        return Array(all.filter { query.isEmpty || $0.title.localizedCaseInsensitiveContains(query) }.prefix(30))
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Image(systemName: "magnifyingglass").foregroundStyle(.secondary)
                TextField("Search or run a command", text: $query)
                    .textFieldStyle(.plain)
                    .focused($focused)
                    .onSubmit { open(highlighted) }
            }
            .padding(14)
            Divider()
            ScrollViewReader { proxy in
                ScrollView {
                    VStack(alignment: .leading, spacing: 4) {
                        if results.isEmpty { Text("No matches").foregroundStyle(.secondary) }
                        ForEach(results.indices, id: \.self) { index in
                            Button { open(index) } label: {
                                Label(results[index].title, systemImage: results[index].symbol)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(7)
                                    .background(index == highlighted ? Color.accentColor.opacity(0.16) : .clear,
                                                in: RoundedRectangle(cornerRadius: 6))
                            }
                            .buttonStyle(.plain)
                            .id(index)
                        }
                    }
                    .padding(8)
                }
                .onChange(of: highlighted) { _, index in proxy.scrollTo(index) }
            }
        }
        .frame(width: 520, height: 350)
        .onAppear { focused = true }
        .onChange(of: query) { _, _ in highlighted = 0 }
        .onKeyPress(.upArrow) { highlighted = max(0, highlighted - 1); return .handled }
        .onKeyPress(.downArrow) { highlighted = min(max(0, results.count - 1), highlighted + 1); return .handled }
        .onExitCommand { dismiss() }
    }

    private func open(_ index: Int) {
        guard results.indices.contains(index) else { return }
        let action = results[index].activate
        dismiss()
        action()
    }
}
