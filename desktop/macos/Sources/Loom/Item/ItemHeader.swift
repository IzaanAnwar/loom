import SwiftUI

/// The short name in 17 pt, and the full title under it when it says more.
struct ItemTitle: View {
    let short: String
    let title: String

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(short)
                .font(TextStyle.heading)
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
            TitleField(title: item.title, font: TextStyle.heading) { title in
                if let title { Task { await model.rename(item.selection, to: title) } } else { model.shell.renaming = nil }
            }
        } else {
            ItemTitle(short: item.short, title: item.title)
                .onTapGesture(count: 2) { model.shell.renaming = item.selection }
                .help("Double-click to rename (⇧⌘R)")
        }
    }
}

/// Where the item is in five steps: planned, worked on, in review, on its way, shipped. Done steps are grey, the
/// current one takes the item's status colour, and a shipped item is all green. Each step names itself on hover.
struct Steps: View {
    let stage: String
    /// The item's status colour: its place's, else its step's, never the accent, which is for what can be pressed.
    var hue: Color?

    /// The status colour a step stands for, for an item whose place loom didn't say (quiet, or not on this laptop).
    static func hue(_ stage: String) -> Color {
        switch step(stage) {
        case 1: Ink.working
        case 2: Ink.merged
        case 3, 4: Ink.ok
        default: Ink.tertiary
        }
    }

    static let names = ["Planned", "Being worked on", "In review", "On its way", "Shipped"]

    static func step(_ stage: String) -> Int {
        switch stage {
        case "planned": 0
        case "building": 1
        case "in_pr": 2
        case "merged", "on_qa": 3
        // Verified on QA counts as shipped, as loom's finish time does: a finished item's steps are all done.
        case "qa_verified", "in_prod": 4
        default: 0
        }
    }

    var body: some View {
        let current = Self.step(stage)
        let shipped = stage == "in_prod"
        HStack(spacing: 4) {
            ForEach(0..<Self.names.count, id: \.self) { index in
                Capsule()
                    .fill(shipped ? Ink.ok : index < current ? Ink.tertiary : index == current ? hue ?? Self.hue(stage) : Ink.fill)
                    .frame(height: 3)
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                    .help(Self.names[index])
            }
        }
        .padding(.vertical, -4)
        .accessibilityElement()
        .accessibilityLabel("Stage: \(Self.names[current])")
    }
}
