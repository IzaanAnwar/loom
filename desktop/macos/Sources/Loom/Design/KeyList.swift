import SwiftUI

/// The keys of a list drawn by hand, as a source list takes them: ↑ and ↓ (← and → across a row of tabs) step to the
/// next row and pick it, Return and Space open the picked row. While the list holds the keyboard it draws the focus
/// ring round itself, and a click inside it gives it the keyboard unless it holds text fields.
struct KeyList<ID: Hashable>: ViewModifier {
    let ids: [ID]
    let current: ID?
    var axis: Axis = .vertical
    var takesFocus = false
    /// Off where the list holds text fields: a click in one must leave the keyboard with it.
    var clickFocuses = true
    let pick: (ID) -> Void
    var open: ((ID) -> Void)?
    @FocusState private var focused: Bool

    func body(content: Content) -> some View {
        content
            .focusable()
            .focusEffectDisabled()
            .focused($focused)
            .overlay {
                if focused {
                    RoundedRectangle(cornerRadius: Radius.row, style: .continuous)
                        .strokeBorder(Color(nsColor: .keyboardFocusIndicatorColor), lineWidth: 2)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .simultaneousGesture(TapGesture().onEnded { if clickFocuses { focused = true } })
            .onKeyPress(keys: axis == .vertical ? [.upArrow, .downArrow] : [.leftArrow, .rightArrow]) { press in
                let forward = press.key == .downArrow || press.key == .rightArrow
                guard let next = Self.step(ids, from: current, by: forward ? 1 : -1) else { return .ignored }
                if next != current { pick(next) }
                return .handled
            }
            .onKeyPress(keys: [.return, .space]) { press in
                guard press.modifiers.isEmpty, let current, ids.contains(current) else { return .ignored }
                (open ?? pick)(current)
                return .handled
            }
            .onAppear { if takesFocus { focused = true } }
    }

    /// The row `by` steps from `current`, held at the ends; with none picked, the first (or the last going back).
    static func step(_ ids: [ID], from current: ID?, by offset: Int) -> ID? {
        guard !ids.isEmpty else { return nil }
        guard let current, let at = ids.firstIndex(of: current) else { return offset > 0 ? ids.first : ids.last }
        return ids[min(max(at + offset, 0), ids.count - 1)]
    }
}

extension View {
    /// Arrow keys, Return and Space for a hand-drawn list; see `KeyList`.
    func keyList<ID: Hashable>(_ ids: [ID], current: ID?, axis: Axis = .vertical, takesFocus: Bool = false,
                               clickFocuses: Bool = true, pick: @escaping (ID) -> Void,
                               open: ((ID) -> Void)? = nil) -> some View {
        modifier(KeyList(ids: ids, current: current, axis: axis, takesFocus: takesFocus, clickFocuses: clickFocuses,
                         pick: pick, open: open))
    }
}
