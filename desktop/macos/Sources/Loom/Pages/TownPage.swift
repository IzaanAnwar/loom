import SwiftUI

/// loom town: every session a home in its repo's district, its helpers at the stalls, the owner's door, the town hall
/// with its laws, the yard and memory lane. A home's inside is the office. "Open conversation" goes to Room.
struct TownPage: View {
    let model: TodayModel

    var body: some View {
        PageFrame(title: "Town") {
            RoomOffice(model: model) { session in model.showSession(session) }
        }
    }
}
