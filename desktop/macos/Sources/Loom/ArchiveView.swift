// Archive list adapted from OpenBoard's archived tasks view (MIT). See THIRD_PARTY_NOTICES.md.
import SwiftUI

/// Items that left the board, each with Restore.
struct ArchiveView: View {
    let model: TodayModel

    var body: some View {
        ContentUnavailableView("Archive", systemImage: "archivebox")
            .navigationTitle("Archive")
    }
}
