import SwiftUI

/// An item's head, the same in the panel, its own window and its full page: the short name, the full title under it
/// when that says more, and where it is in five steps.
struct ItemHeader: View {
    let short: String
    let title: String
    let stage: String

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            ItemTitle(short: short, title: title)
            Steps(stage: stage).padding(.top, 2)
        }
    }
}

/// The short name in 17 pt, and the full title under it when it says more.
struct ItemTitle: View {
    let short: String
    let title: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(short)
                .font(.system(size: 17, weight: .semibold))
                .tracking(-0.17)
                .foregroundStyle(Ink.label)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            if let lead = title.withoutLeading(short) {
                Text(lead).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .textSelection(.enabled)
    }
}

/// The short name, and the full title under it when it says more; renamed in place with a double-click or ⇧⌘R.
struct TitleLine: View {
    let model: TodayModel
    let item: BoardItem

    var body: some View {
        if model.shell.renaming == item.selection {
            TitleField(title: item.title, font: .system(size: 17, weight: .semibold)) { title in
                if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
            }
        } else {
            ItemTitle(short: item.short, title: item.title)
                .onTapGesture(count: 2) { model.shell.renaming = item.selection }
                .help("Double-click to rename (⇧⌘R)")
        }
    }
}

/// Where the item is in five steps: started, in review, merged and on its way, then live. Done steps are grey, the
/// current one the accent.
struct Steps: View {
    let stage: String

    static func step(_ stage: String) -> Int {
        switch stage {
        case "planned": 0
        case "building": 1
        case "in_pr": 2
        case "merged", "on_qa", "qa_verified": 3
        case "in_prod": 5
        default: 0
        }
    }

    var body: some View {
        let current = Self.step(stage)
        HStack(spacing: 4) {
            ForEach(0..<5, id: \.self) { index in
                Capsule()
                    .fill(index < current ? Ink.tertiary : index == current ? Ink.accent : Ink.fill)
                    .frame(height: 3)
            }
        }
        .accessibilityElement()
        .accessibilityLabel("Stage: \(StageTrack.name(stage))")
    }
}
