import SwiftUI

/// A state as a quiet word beside a row: no pill and no colour, except red for what failed.
struct StateWord: View {
    let text: String
    var isBad = false

    init(_ text: String, isBad: Bool = false) {
        self.text = text
        self.isBad = isBad
    }

    /// A state loom records ("in_pr", "qa_verified", "running") as a person says it; nothing for one that says nothing.
    init?(state: String?) {
        guard let state, !state.isEmpty, !["none", "unknown"].contains(state) else { return nil }
        self.init(PlainWords.state(state), isBad: PlainWords.failed(state))
    }

    /// A pull request's CI, or nothing before it reports.
    init?(ci: String?) {
        switch ci {
        case "success": self.init("CI passed")
        case "failure": self.init("CI failed", isBad: true)
        case "pending": self.init("CI running")
        default: return nil
        }
    }

    /// A pull request's review, or nothing before one.
    init?(review: String?) {
        switch review {
        case "approved": self.init("Approved")
        case "changes_requested": self.init("Changes asked for")
        case "commented": self.init("Commented")
        default: return nil
        }
    }

    var body: some View {
        Text(text).font(TextStyle.callout).foregroundStyle(isBad ? AnyShapeStyle(Ink.bad) : AnyShapeStyle(Ink.quiet)).lineLimit(1).fixedSize()
    }
}
