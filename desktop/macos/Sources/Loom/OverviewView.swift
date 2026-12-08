// Overview layout adapted from OpenBoard's home view (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Each space's progress across the shared board.
struct OverviewView: View {
    let model: TodayModel

    var body: some View {
        ContentUnavailableView("Overview", systemImage: "chart.bar.xaxis")
            .navigationTitle("Overview")
    }
}

/// How much of each module or label is done.
struct GroupProgressView: View {
    enum Kind { case modules, labels }
    let model: TodayModel
    let kind: Kind

    var body: some View {
        ContentUnavailableView(kind == .modules ? "Modules" : "Labels", systemImage: kind == .modules ? "shippingbox" : "tag")
            .navigationTitle(kind == .modules ? "Modules" : "Labels")
    }
}
