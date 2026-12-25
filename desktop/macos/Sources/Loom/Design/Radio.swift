import SwiftUI

/// A round choice: a ring, filled in the accent with a dot when picked.
struct Radio: View {
    let isOn: Bool

    var body: some View {
        Circle()
            .strokeBorder(isOn ? Ink.accent : Ink.tertiary, lineWidth: 1.5)
            .frame(width: 15, height: 15)
            .overlay {
                if isOn { Circle().fill(Ink.accent).frame(width: 7, height: 7) }
            }
            .accessibilityHidden(true)
    }
}
