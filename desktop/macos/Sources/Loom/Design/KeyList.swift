import AppKit
import SwiftUI

/// The keys of a list drawn by hand, as a source list takes them: ↑ and ↓ (← and → across a row of tabs) step to the
/// next row and pick it, Return and Space open the picked row. The list acts only while it holds the keyboard itself:
/// a text field inside it keeps every key typed in it. While the list holds the keyboard it draws the focus ring round
/// itself, and a click inside it gives it the keyboard unless it holds text fields.
struct KeyList<ID: Hashable>: ViewModifier {
    let ids: [ID]
    let current: ID?
    /// What VoiceOver calls the list when Tab lands on it.
    let label: String
    var axis: Axis = .vertical
    /// Takes the keyboard when it appears, unless a text field has it.
    var takesFocus = false
    /// Off where the list holds text fields: a click in one must leave the keyboard with it.
    var clickFocuses = true
    /// A count that gives the list the keyboard each time it changes (Return or → in the sidebar moves into the page).
    var enters: Int?
    /// Says whether the list holds the keyboard.
    var holdsKeys: Binding<Bool>?
    /// → in a vertical list: leave it for what it opened.
    var forward: (() -> Void)?
    let pick: (ID) -> Void
    var open: ((ID) -> Void)?
    @FocusState private var focused: Bool
    @State private var window = WindowProbe.Box()

    func body(content: Content) -> some View {
        content
            .focusable()
            .focusEffectDisabled()
            .focused($focused)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(label)
            .overlay {
                if focused {
                    RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
                        .strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 2)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .background(WindowProbe(box: window))
            .simultaneousGesture(TapGesture().onEnded { if clickFocuses { focused = true } })
            .onKeyPress(keys: axis == .vertical ? [.upArrow, .downArrow] : [.leftArrow, .rightArrow]) { press in
                guard holdsTheKeys else { return .ignored }
                let forward = press.key == .downArrow || press.key == .rightArrow
                guard let next = Self.step(ids, from: current, by: forward ? 1 : -1) else { return .ignored }
                if next != current { pick(next) }
                return .handled
            }
            .onKeyPress(.rightArrow) {
                guard axis == .vertical, holdsTheKeys, let forward else { return .ignored }
                forward()
                return .handled
            }
            .onKeyPress(keys: [.return, .space]) { press in
                guard holdsTheKeys, press.modifiers.isEmpty, let current, ids.contains(current) else { return .ignored }
                (open ?? pick)(current)
                return .handled
            }
            .onAppear { if takesFocus { takeFocus() } }
            .onChange(of: enters) { _, _ in takeFocus() }
            .onChange(of: focused, initial: true) { _, now in
                if holdsKeys?.wrappedValue != now { holdsKeys?.wrappedValue = now }
            }
    }

    /// The list itself has the keyboard, not a field inside it.
    private var holdsTheKeys: Bool { focused && window.textHasKeys == false }

    /// Takes the keyboard unless someone is typing: a field in use keeps it. Before the list is in its window there is
    /// no telling, so it asks again on the next turn.
    private func takeFocus(again: Bool = true) {
        switch window.textHasKeys {
        case false?: focused = true
        case nil where again: Task { takeFocus(again: false) }
        default: break
        }
    }

    /// The row `by` steps from `current`, held at the ends; with none picked, the first (or the last going back).
    static func step(_ ids: [ID], from current: ID?, by offset: Int) -> ID? {
        guard !ids.isEmpty else { return nil }
        guard let current, let at = ids.firstIndex(of: current) else { return offset > 0 ? ids.first : ids.last }
        return ids[min(max(at + offset, 0), ids.count - 1)]
    }
}

/// Finds the window a view is in, so a key handler can ask what holds the keyboard there.
struct WindowProbe: NSViewRepresentable {
    @MainActor final class Box {
        weak var view: NSView?
        /// A text field or text view has the keyboard (AppKit's field editor is an `NSText`); nil before the view is
        /// in a window.
        var textHasKeys: Bool? {
            guard let window = view?.window else { return nil }
            return window.firstResponder is NSText
        }
    }

    let box: Box

    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        box.view = view
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        box.view = view
    }
}

extension View {
    /// Arrow keys, Return and Space for a hand-drawn list; see `KeyList`.
    func keyList<ID: Hashable>(_ ids: [ID], current: ID?, label: String, axis: Axis = .vertical,
                               takesFocus: Bool = false, clickFocuses: Bool = true, enters: Int? = nil,
                               holdsKeys: Binding<Bool>? = nil, forward: (() -> Void)? = nil,
                               pick: @escaping (ID) -> Void, open: ((ID) -> Void)? = nil) -> some View {
        modifier(KeyList(ids: ids, current: current, label: label, axis: axis, takesFocus: takesFocus,
                         clickFocuses: clickFocuses, enters: enters, holdsKeys: holdsKeys, forward: forward,
                         pick: pick, open: open))
    }
}
