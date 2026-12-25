import SwiftUI

/// A small grey label over a section, with how many it holds when that helps: "Being worked on", "Parts 3".
struct SectionLabel: View {
    let title: String
    var count: Int?
    var top: CGFloat = 24

    init(_ title: String, count: Int? = nil, top: CGFloat = 24) {
        self.title = title
        self.count = count
        self.top = top
    }

    var body: some View {
        HStack(spacing: 6) {
            Text(title)
            if let count { Text("\(count)").fontWeight(.regular).monospacedDigit() }
        }
        .font(TextStyle.label)
        .foregroundStyle(Ink.tertiary)
        .padding(.horizontal, 10)
        .padding(.top, top)
        .padding(.bottom, 6)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// A group's heading that folds it: a turning chevron, the title and its count, once known.
struct FoldHead: View {
    let title: String
    let count: Int?
    let isOpen: Bool
    let toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            HStack(spacing: 8) {
                Image(systemName: "chevron.right")
                    .font(Glyph.fold)
                    .foregroundStyle(Ink.tertiary)
                    .rotationEffect(.degrees(isOpen ? 90 : 0))
                Text(title).foregroundStyle(Ink.secondary)
                if let count {
                    Text("\(count)").fontWeight(.regular).foregroundStyle(Ink.tertiary).monospacedDigit()
                        .contentTransition(.numericText())
                }
                Spacer(minLength: 0)
            }
            .font(TextStyle.rowTitle)
            .padding(.horizontal, 12)
            .frame(height: 36)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row())
        .accessibilityLabel(count.map { "\(title), \($0)" } ?? title)
        .accessibilityAddTraits(.isHeader)
        .accessibilityValue(isOpen ? "open" : "folded")
        .accessibilityHint(isOpen ? "Folds the group" : "Opens the group")
    }
}

/// A notice on the needs-you colour: the cause, and what clears it.
struct Banner<Actions: View>: View {
    let title: String
    let detail: String?
    var symbol = "exclamationmark.triangle"
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: Radius.card, style: .continuous)
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: symbol).font(Glyph.banner).foregroundStyle(Ink.ask).padding(.top, 1)
            VStack(alignment: .leading, spacing: 6) {
                Text(title).font(TextStyle.headline).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
                if let detail { Text(detail).font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true) }
                actions()
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .background(shape.fill(Ink.askFill))
        .overlay(shape.strokeBorder(Ink.askLine, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }
}

extension Banner where Actions == EmptyView {
    init(title: String, detail: String?, symbol: String = "exclamationmark.triangle") {
        self.init(title: title, detail: detail, symbol: symbol) { EmptyView() }
    }
}

/// A row in a list group: a fill under the pointer and while pressed or picked.
struct ListRow<Content: View>: View {
    var isSelected = false
    /// Its sides' padding: none for content that brings its own.
    var inset: CGFloat = 10
    let action: (() -> Void)?
    @ViewBuilder var content: () -> Content

    init(isSelected: Bool = false, inset: CGFloat = 10, action: (() -> Void)? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.isSelected = isSelected
        self.inset = inset
        self.action = action
        self.content = content
    }

    var body: some View {
        let row = HStack(spacing: 10) { content() }
            .font(TextStyle.body)
            .padding(.horizontal, inset)
            .frame(minHeight: 34)
            .contentShape(Rectangle())
        if let action {
            Button(action: action) { row }.buttonStyle(.row(selected: isSelected))
        } else {
            row
        }
    }
}
