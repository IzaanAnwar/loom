import SwiftUI

/// An ask's options as plain radio rows. The one the asker marked "(Recommended)" says so and starts picked; with
/// none marked, nothing is picked until he picks.
struct AskOptions: View {
    static let mark = " (Recommended)"

    let options: [String]
    let descriptions: [String]
    @Binding var picked: Int?

    /// The option the asker recommends, by its mark; nil when none or more than one carries it.
    static func recommended(_ options: [String]) -> Int? {
        let marked = options.indices.filter { options[$0].hasSuffix(mark) }
        return marked.count == 1 ? marked[0] : nil
    }

    var body: some View {
        let recommended = Self.recommended(options)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(options.enumerated()), id: \.offset) { index, option in
                let isOn = picked == index
                let isRecommended = index == recommended
                // A pick lands in the click's own frame, as a Mac radio does, and Send turns on with it.
                Button {
                    picked = index
                } label: {
                    HStack(alignment: .firstTextBaseline, spacing: 10) {
                        Radio(isOn: isOn).alignmentGuide(.firstTextBaseline) { $0[VerticalAlignment.center] + 4.5 }
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(option.replacingOccurrences(of: Self.mark, with: "")).foregroundStyle(Ink.label)
                                if isRecommended { Text("Recommended").font(TextStyle.callout).foregroundStyle(Ink.tertiary) }
                            }
                            if descriptions.indices.contains(index), !descriptions[index].isEmpty {
                                Text(descriptions[index]).font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 8)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.row())
                .accessibilityAddTraits(isOn ? [.isSelected] : [])
                .accessibilityValue(isOn ? "picked" : "")
                .accessibilityHint(isRecommended ? "Recommended" : "")
            }
        }
        .keyList(Array(options.indices), current: picked) { picked = $0 }
        .padding(.leading, -10)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Options")
    }
}

/// Turning a gate down: a reason the session reads, then Reject.
struct RejectForm: View {
    let cancel: () -> Void
    let reject: (String) -> Void
    @State private var reason = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Reject This").font(TextStyle.headline)
            TextField("Why", text: $reason, prompt: Text("Why (the session reads it)").foregroundStyle(Ink.tertiary), axis: .vertical)
                .lineLimit(2...5)
                .frame(width: Metrics.popover)
            HStack {
                Spacer()
                Button("Cancel", action: cancel).buttonStyle(.secondary).keyboardShortcut(.cancelAction)
                Button("Reject") { reject(reason.trimmed) }
                    .buttonStyle(.primary)
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(14)
    }
}
