import SwiftUI

/// The item panel. The page makes room for it at once and the panel slides into that room, so the two never overlap;
/// it fades out when it closes. Another item swaps only the content: the old one fades out in 80 ms,
/// then the new one is built and fades in over 120 ms, so two items' text never shows at once and the click that
/// asked for it is answered before the new item is laid out.
struct ItemPanelColumn: View {
    let model: TodayModel
    private enum Shown: Hashable { case item(TodayModel.Selection), plan(String) }
    @State private var shown: Shown?
    @State private var visible = true
    @State private var swapping: Task<Void, Never>?
    @State private var arrived = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var wanted: Shown? {
        if let selection = model.selection { return .item(selection) }
        return model.shownPlan.map(Shown.plan)
    }

    var body: some View {
        ZStack {
            switch shown {
            case .item(let selection)?: ItemDetail(model: model, selection: selection, isPanel: true).id(selection)
            case .plan(let id)?:
                PlanPanel(model: model, ask: model.snapshot?.cards.first { $0["id"].string == id }.map(Ask.init) ?? Ask(card: .null)).id(id)
            case nil: Color.clear
            }
        }
        .opacity(visible ? 1 : 0)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(Ink.window)
        .offset(x: arrived || reduceMotion ? 0 : Metrics.panel)
        .opacity(arrived || !reduceMotion ? 1 : 0)
        // From where it was first drawn, off the window's edge, once that frame is on screen.
        .onAppear { afterThisFrame { withAnimation(reduceMotion ? Motion.fade : Motion.panel) { arrived = true } } }
        .onChange(of: wanted, initial: true) { old, new in swap(from: old, to: new) }
    }

    private func swap(from old: Shown?, to new: Shown?) {
        swapping?.cancel()
        guard let new else { return }
        // The panel itself is sliding in: its first content follows on the next pass, so the click is answered first.
        guard old != nil, shown != nil else {
            visible = true
            afterThisFrame { shown = new }
            return
        }
        withAnimation(.easeOut(duration: 0.08)) { visible = false }
        swapping = Task {
            try? await Task.sleep(for: .milliseconds(80))
            guard !Task.isCancelled else { return }
            shown = new
            withAnimation(Motion.swap) { visible = true }
        }
    }
}
