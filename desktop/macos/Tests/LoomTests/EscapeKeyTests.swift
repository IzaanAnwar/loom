import AppKit
import SwiftUI
import Testing
@testable import Loom

/// What a test window shows: a panel, and a palette over it.
@MainActor @Observable
final class Layers {
    var panel = false
    var palette = false
}

/// A page with an item panel and a palette Esc may close, as the main window has.
private struct LayeredPage: View {
    let layers: Layers

    var body: some View {
        VStack {
            Text("Page")
            if layers.panel { Text("Panel") }
            if layers.palette { Text("Palette") }
        }
        .closesOnEscape(layers.panel) { layers.panel = false }
        .overlay { Color.clear.closesOnEscape(layers.palette) { layers.palette = false } }
    }
}

@MainActor @Suite(.serialized)
struct EscapeKeyTests {
    /// An Esc nobody uses never reaches the window, so a full-screen window stays in full screen.
    @Test func unusedEscapeNeverReachesTheWindow() {
        let keys = KeyHost(Text("Nothing open").escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        keys.press(.escape)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// With no view holding the keyboard the window is first responder itself; the app's key monitor still takes the
    /// Esc before the window does and closes the top layer.
    @Test func escapeIsTakenWhenTheWindowIsFirstResponder() {
        let layers = Layers()
        layers.panel = true
        let keys = KeyHost(LayeredPage(layers: layers).escapeStaysInWindow())
        keys.window.makeFirstResponder(nil)
        #expect(keys.window.firstResponder === keys.window)
        NSApplication.shared.sendEvent(keys.event(.escape))
        keys.settle()
        #expect(!layers.panel)
        #expect(!keys.window.tookEscape)
        keys.close()
    }

    /// Without the guard the same Esc reaches the window: the test above would see AppKit's answer.
    @Test func escapeReachesAnUnguardedWindow() {
        let keys = KeyHost(Text("Nothing open"))
        keys.window.makeFirstResponder(keys.host)
        keys.press(.escape)
        #expect(keys.window.tookEscape)
        keys.close()
    }

    /// Esc closes the topmost layer only, one per press, and is consumed each time.
    @Test func escapeClosesTheTopmostLayerOnly() {
        let layers = Layers()
        let keys = KeyHost(LayeredPage(layers: layers).escapeStaysInWindow())
        keys.window.makeFirstResponder(keys.host)
        layers.panel = true
        keys.settle()
        layers.palette = true
        keys.settle()
        keys.press(.escape)
        #expect(!layers.palette)
        #expect(layers.panel)
        keys.press(.escape)
        #expect(!layers.panel)
        keys.press(.escape)
        #expect(!keys.window.tookEscape)
        keys.close()
    }
}
