import AppKit
import SwiftUI

/// The things Esc can close in one window, newest last: Esc closes the topmost one only.
@MainActor
final class EscapeLayers {
    private var layers: [(id: UUID, close: () -> Void)] = []

    var count: Int { layers.count }

    func open(_ id: UUID, close: @escaping () -> Void) {
        if let at = layers.firstIndex(where: { $0.id == id }) {
            layers[at].close = close
        } else {
            layers.append((id, close))
        }
    }

    func remove(_ id: UUID) {
        layers.removeAll { $0.id == id }
    }

    /// Closes the topmost layer; false when none is open.
    @discardableResult
    func closeTop() -> Bool {
        guard let top = layers.popLast() else { return false }
        top.close()
        return true
    }
}

extension EnvironmentValues {
    @Entry var escapeLayers: EscapeLayers?
}

extension View {
    /// Registers a panel, popover or thread as closable by Esc while `isOpen`; the newest open one closes first.
    func closesOnEscape(_ isOpen: Bool, close: @escaping () -> Void) -> some View {
        modifier(EscapeLayer(isOpen: isOpen, close: close))
    }

    /// Keeps Esc inside this window: an Esc no view used closes the topmost layer and is consumed, so it never reaches
    /// the window, where AppKit would leave full screen.
    func escapeStaysInWindow() -> some View {
        modifier(EscapeRoot())
    }

    /// A sheet's Esc: it closes the sheet whatever buttons the sheet shows, and never reaches the window under it.
    func closesSheetOnEscape(_ close: @escaping () -> Void) -> some View {
        closesOnEscape(true, close: close).escapeStaysInWindow()
    }
}

private struct EscapeLayer: ViewModifier {
    let isOpen: Bool
    let close: () -> Void
    @Environment(\.escapeLayers) private var layers
    @State private var id = UUID()

    func body(content: Content) -> some View {
        content
            .onChange(of: isOpen, initial: true) { _, open in
                if open { layers?.open(id, close: close) } else { layers?.remove(id) }
            }
            .onDisappear { layers?.remove(id) }
    }
}

private struct EscapeRoot: ViewModifier {
    @State private var layers = EscapeLayers()

    func body(content: Content) -> some View {
        content
            .environment(\.escapeLayers, layers)
            .background(EscapeGuard(layers: layers))
    }
}

/// Puts an `EscapeCatcher` in its window's responder chain, between the content view and the window.
struct EscapeGuard: NSViewRepresentable {
    let layers: EscapeLayers

    func makeNSView(context: Context) -> EscapeGuardView {
        let view = EscapeGuardView()
        view.catcher.dismiss = { [layers] in layers.closeTop() }
        return view
    }

    func updateNSView(_ view: EscapeGuardView, context: Context) {}
}

final class EscapeGuardView: NSView {
    let catcher = EscapeCatcher()
    private var monitor: Any?

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        guard let window else { return }
        catcher.insert(in: window)
        // With no view holding the keyboard the window itself is first responder and would take Esc directly.
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self, weak window] event in
            guard let self, let window, event.window === window, window.firstResponder === window,
                  EscapeCatcher.isEscape(event) else { return event }
            catcher.dismiss()
            return nil
        }
    }

    override func removeFromSuperview() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        super.removeFromSuperview()
    }
}

/// The last responder before the window: it takes every Esc and ⌘. that reached it unused and closes the topmost
/// layer, so AppKit's own answer (leaving full screen) never runs.
final class EscapeCatcher: NSResponder {
    var dismiss: () -> Void = {}

    static func isEscape(_ event: NSEvent) -> Bool {
        event.type == .keyDown && event.keyCode == 53
            && event.modifierFlags.intersection(.deviceIndependentFlagsMask).subtracting([.capsLock, .numericPad, .function]).isEmpty
    }

    /// Sits between the window's content view and whatever followed it. Inserting it again is a no-op.
    func insert(in window: NSWindow) {
        guard let content = window.contentView, content.nextResponder !== self else { return }
        nextResponder = content.nextResponder
        content.nextResponder = self
    }

    override func cancelOperation(_ sender: Any?) {
        dismiss()
    }

    override func keyDown(with event: NSEvent) {
        if Self.isEscape(event) { dismiss() } else { super.keyDown(with: event) }
    }

    override func doCommand(by selector: Selector) {
        if selector == #selector(cancelOperation(_:)) { dismiss() } else { super.doCommand(by: selector) }
    }
}
