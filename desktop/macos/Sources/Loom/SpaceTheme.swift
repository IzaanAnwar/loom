// Space themes adapted from OpenBoard's SpaceTheme.swift (MIT). See THIRD_PARTY_NOTICES.md.
import AppKit
import SwiftUI

/// A space's window theme: a gradient of up to three colors, a light, dark or system sidebar, how solid the tint
/// is, and grain.
struct SpaceTheme: Equatable {
    /// Always three stops, so themes with different color counts blend stop by stop.
    var stops: [Color]
    var mode: ThemeMode
    var base: Color
    var baseOpacity: Double
    /// 0 to 1.
    var intensity: Double
    /// 0 to 1.
    var grain: Double

    static let none = SpaceTheme(colors: [.gray], mode: .auto, intensity: 0, grain: 0)

    init(colors: [Color], mode: ThemeMode, intensity: Double, grain: Double) {
        let colors = colors.isEmpty ? [Color.gray] : colors
        switch colors.count {
        case 1: stops = [colors[0], colors[0], colors[0]]
        case 2: stops = [colors[0], colors[0].mix(with: colors[1], by: 0.5), colors[1]]
        default: stops = Array(colors.prefix(3))
        }
        self.mode = mode
        switch mode {
        case .light: (base, baseOpacity) = (Color(white: 0.965), 1)
        case .dark: (base, baseOpacity) = (Color(white: 0.13), 1)
        case .auto: (base, baseOpacity) = (Color(white: 0.5), 0)
        }
        self.intensity = intensity
        self.grain = grain
    }

    init(_ style: SpaceStyle?) {
        guard let style else {
            self = .none
            return
        }
        let colors = style.colors.compactMap(HSB.init(hex:)).map(\.color)
        self.init(
            colors: colors,
            mode: style.mode,
            intensity: Double(style.intensity.clamped(to: 0...100)) / 100,
            grain: Double(style.grain.clamped(to: 0...100)) / 100
        )
    }

    /// The color scheme the sidebar uses for this theme; `nil` follows the system.
    var colorScheme: ColorScheme? {
        switch mode {
        case .light: .light
        case .dark: .dark
        case .auto: nil
        }
    }
}

/// A color as hue, saturation and brightness, each 0 to 1, stored as `#RRGGBB`.
struct HSB: Equatable {
    var hue: Double
    var saturation: Double
    var brightness: Double

    init(hue: Double, saturation: Double, brightness: Double) {
        self.hue = hue
        self.saturation = saturation
        self.brightness = brightness
    }

    init?(hex: String) {
        let digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        guard digits.count == 6, let value = UInt32(digits, radix: 16) else { return nil }
        self.init(NSColor(
            srgbRed: CGFloat((value >> 16) & 0xFF) / 255,
            green: CGFloat((value >> 8) & 0xFF) / 255,
            blue: CGFloat(value & 0xFF) / 255,
            alpha: 1
        ))
    }

    init(_ color: Color) {
        self.init(NSColor(color))
    }

    private init(_ color: NSColor) {
        var hue: CGFloat = 0, saturation: CGFloat = 0, brightness: CGFloat = 0, alpha: CGFloat = 0
        (color.usingColorSpace(.sRGB) ?? color).getHue(&hue, saturation: &saturation, brightness: &brightness, alpha: &alpha)
        self.init(hue: hue, saturation: saturation, brightness: brightness)
    }

    var color: Color {
        Color(hue: hue, saturation: saturation, brightness: brightness)
    }

    var hex: String {
        let color = NSColor(colorSpace: .sRGB, hue: hue, saturation: saturation, brightness: brightness, alpha: 1)
        func byte(_ component: CGFloat) -> Int { Int((component.clamped(to: 0...1) * 255).rounded()) }
        return String(format: "#%02X%02X%02X", byte(color.redComponent), byte(color.greenComponent), byte(color.blueComponent))
    }
}

/// The theme gradient and grain behind the sidebar (or, as a lighter wash, behind the page).
struct ThemeBackground: View {
    var theme: SpaceTheme
    var isWash = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let isDark = (isWash ? colorScheme : theme.colorScheme ?? colorScheme) == .dark
        // Intensity is how solid the sidebar is: at 0 the desktop shows through the material with a light tint; at
        // 100 it is an opaque base with the full gradient over it.
        let strength = isWash
            ? theme.intensity * (isDark ? 0.55 : 0.7) * 0.22
            : (0.25 + 0.55 * theme.intensity) * (isDark ? 0.8 : 1)
        ZStack {
            if !isWash {
                let base = theme.baseOpacity > 0 ? theme.base : Color(white: isDark ? 0.13 : 0.965)
                base.opacity(0.92 * theme.intensity)
            }
            LinearGradient(colors: theme.stops, startPoint: .topLeading, endPoint: .bottomTrailing)
                .opacity(theme == .none ? 0 : strength)
            if theme.grain > 0 && strength > 0 {
                Grain.image
                    .resizable(resizingMode: .tile)
                    .blendMode(isDark ? .plusLighter : .multiply)
                    .opacity(theme.grain * (isDark ? 0.08 : 0.14) * (isWash ? 0.5 : 1))
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .animation(.easeInOut(duration: 0.3), value: theme)
    }
}

/// A small tile of fixed noise, seeded so it is the same on every run.
enum Grain {
    static let image: Image = {
        let side = 128
        var state: UInt64 = 0x9E37_79B9_7F4A_7C15
        var pixels = [UInt8](repeating: 0, count: side * side)
        for index in pixels.indices {
            state = state &* 6_364_136_223_846_793_005 &+ 1_442_695_040_888_963_407
            pixels[index] = UInt8(truncatingIfNeeded: state >> 56)
        }
        guard let provider = CGDataProvider(data: Data(pixels) as CFData),
              let cgImage = CGImage(
                  width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: side,
                  space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue),
                  provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent
              )
        else { return Image(systemName: "circle") }
        return Image(decorative: cgImage, scale: 2)
    }()
}

/// The translucent material AppKit uses behind sidebars.
struct SidebarMaterial: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .sidebar
        view.blendingMode = .behindWindow
        view.state = .followsWindowActiveState
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}

extension TodayModel {
    /// The theme of the space the sidebar shows; every space at once has no theme.
    var spaceTheme: SpaceTheme {
        SpaceTheme(shell.style(of: shell.spaceKey))
    }

    /// The light or dark mode of the current space's theme; `nil` follows the system.
    func spaceScheme(tint: ThemeTint) -> ColorScheme? {
        tint == .off ? nil : spaceTheme.colorScheme
    }
}
