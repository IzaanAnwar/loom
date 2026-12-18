import SwiftUI

extension TodayModel {
    /// A place from the sidebar: its row lights in the click's frame, the page follows on the next pass.
    func go(to place: Destination) {
        guard page != place else { return }
        shell.heading = "page:\(place.rawValue)"
        afterThisFrame { [self] in
            page = place
            shell.heading = nil
        }
    }

    func go(toAgent id: String) {
        guard page != .agent || shownAgent != id else { return }
        shell.heading = "agent:\(id)"
        afterThisFrame { [self] in
            showAgent(id)
            shell.heading = nil
        }
    }
}

extension TodayModel {
    /// Whether the shared board comes from a hub: the one answer every page gives.
    enum Hub: Equatable {
        case checking, connected, notLinked
        case failing(String)

        var words: String {
            switch self {
            case .checking: "Checking the hub"
            case .connected: "Hub connected"
            case .notLinked: "No hub linked"
            case .failing: "Hub not reachable"
            }
        }

        var detail: String? {
            switch self {
            case .checking: nil
            case .connected: "The shared board is up to date with the hub"
            case .notLinked: "This Mac isn’t linked to a hub, so there is no shared board and no teammates"
            case .failing(let why): why
            }
        }
    }

    func toggleSidebar() {
        // It leaves quicker than it came.
        withMotion(shell.sidebarShown ? Motion.exit : Motion.sidebar) { shell.sidebarShown.toggle() }
    }

    /// The next or previous repo, with all of them first.
    func showAdjacentSpace(_ offset: Int) {
        let keys: [String?] = [nil] + shell.spaces.map(\.key)
        let index = keys.firstIndex(of: shell.spaceKey) ?? 0
        shell.spaceKey = keys[(index + offset + keys.count) % keys.count]
    }
}
