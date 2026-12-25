import SwiftUI

/// Room's Previous and Next Conversation (⌥↑, ⌥↓), as items for the Navigate menu: they work while Room is open and
/// are dimmed otherwise.
struct RoomStepCommands: View {
    @FocusedValue(\.roomSteps) private var steps

    var body: some View {
        Button("Previous Conversation") { steps?.previous() }
            .keyboardShortcut(.upArrow, modifiers: .option)
            .disabled(steps == nil)
        Button("Next Conversation") { steps?.next() }
            .keyboardShortcut(.downArrow, modifiers: .option)
            .disabled(steps == nil)
    }
}

/// Room's way to step through its conversations, handed to the menu bar.
struct RoomSteps {
    let previous: () -> Void
    let next: () -> Void

    init(previous: @escaping () -> Void, next: @escaping () -> Void) {
        self.previous = previous
        self.next = next
    }
}

extension FocusedValues {
    @Entry var roomSteps: RoomSteps?
}
