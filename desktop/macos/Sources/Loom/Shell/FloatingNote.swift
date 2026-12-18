import SwiftUI

/// What the last action did, for a few seconds, or why it failed, until it is dismissed. It floats over the page, so
/// nothing under it moves.
struct ActionResult: View {
    let model: TodayModel

    var body: some View {
        ZStack {
            if let failure = model.failure, !model.showsInPlace(failure) {
                FloatingNote(text: failure.text, isError: true) { model.failure = nil }
            } else if let notice = model.notice {
                FloatingNote(text: notice, isError: false) { model.notice = nil }
                    .task(id: notice) {
                        try? await Task.sleep(for: .seconds(4))
                        if model.notice == notice { model.notice = nil }
                    }
            } else if model.snapshot != nil, let error = model.error {
                FloatingNote(text: "Not up to date: \(error)", isError: true) { model.error = nil }
            }
        }
        .motion(Motion.panel, value: model.failure?.text ?? model.notice ?? (model.snapshot != nil ? model.error : nil))
    }
}

/// One line of feedback on a raised card at the foot of the window, with a way to dismiss it. It rises in and fades
/// out.
struct FloatingNote: View {
    let text: String
    let isError: Bool
    let dismiss: () -> Void

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 11, style: .continuous)
        HStack(spacing: 10) {
            Image(systemName: isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                .foregroundStyle(isError ? Ink.bad : Ink.ok)
            Text(text).foregroundStyle(Ink.label).lineLimit(4).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            IconButton("xmark", help: "Dismiss", action: dismiss).padding(.trailing, -6)
        }
        .font(TextStyle.body)
        .padding(.leading, 14)
        .padding(.trailing, 10)
        .padding(.vertical, 6)
        .frame(minHeight: 42)
        .frame(maxWidth: 560)
        .fixedSize(horizontal: false, vertical: true)
        .background(shape.fill(Ink.card).shadow(color: .black.opacity(0.16), radius: 18, y: 8))
        .overlay(shape.strokeBorder(Ink.line))
        .padding(26)
        .transition(.reducible(.asymmetric(insertion: .opacity.combined(with: .offset(y: 18)), removal: .opacity)))
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.updatesFrequently)
    }
}

private extension TodayModel {
    /// Whether the open item or the page shows this failure on the thing it is about.
    func showsInPlace(_ failure: Failure) -> Bool {
        guard let id = failure.on else { return false }
        if selectedItem?.id == id { return true }
        guard [.today, .room].contains(page), let snapshot else { return false }
        return snapshot.cards.contains { $0["id"].string == id } || snapshot.asks.contains { $0.id == id }
    }
}
