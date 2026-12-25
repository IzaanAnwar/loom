import SwiftUI

/// A placeholder for a view with nothing to show yet. Nothing shows for half a second, so a quick load flashes
/// nothing; then it fades in.
struct LoadingMark: View {
    @State private var isShown = false

    var body: some View {
        ProgressView()
            .controlSize(.small)
            .opacity(isShown ? 1 : 0)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .task {
                try? await Task.sleep(for: .milliseconds(500))
                withAnimation(.easeOut(duration: 0.15)) { isShown = true }
            }
            .accessibilityLabel("Loading")
    }
}

/// Nothing to show here: what this place is, and the one thing to do next.
extension EmptyState where Actions == EmptyView {
    /// Nothing to show, said in one quiet line inside a section rather than as a whole page's state.
    static func line(_ text: String) -> some View {
        Text(text).font(TextStyle.callout).foregroundStyle(Ink.quiet).padding(.vertical, 2).fixedSize(horizontal: false, vertical: true)
    }
}

struct EmptyState<Actions: View>: View {
    let symbol: String
    let title: String
    var detail: String?
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: symbol)
                .font(Glyph.empty)
                .foregroundStyle(Ink.quiet)
                .padding(.bottom, 4)
                .accessibilityHidden(true)
            Text(title).font(TextStyle.title).foregroundStyle(Ink.label)
            if let detail {
                Text(detail)
                    .font(TextStyle.body)
                    .foregroundStyle(Ink.secondary)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 360)
                    .fixedSize(horizontal: false, vertical: true)
            }
            actions().padding(.top, 8)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .contain)
    }
}

extension EmptyState where Actions == EmptyView {
    init(symbol: String, title: String, detail: String? = nil) {
        self.init(symbol: symbol, title: title, detail: detail) { EmptyView() }
    }
}

/// A read that failed: what failed, the reason loom gave, and Try Again.
struct ErrorState: View {
    let title: String
    let reason: String
    var retry: (() async -> Void)?

    var body: some View {
        EmptyState(symbol: "exclamationmark.triangle", title: title, detail: reason) {
            if let retry { ActionButton("Try Again", action: retry).buttonStyle(.secondary) }
        }
    }
}

/// A read that failed inside part of a page: the reason loom gave, in place of what it would have shown, and Try Again.
struct InlineError: View {
    let reason: String
    var retry: (() async -> Void)?

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill").foregroundStyle(Ink.bad).accessibilityLabel("Failed")
            Text(reason).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            if let retry { ActionButton("Try Again", action: retry).buttonStyle(.aside) }
        }
        .font(TextStyle.callout)
    }
}
