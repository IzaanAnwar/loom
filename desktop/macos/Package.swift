// swift-tools-version: 6.2
import Foundation
import PackageDescription

let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().path
let environment = ProcessInfo.processInfo.environment
let archive = environment["LOOM_RUST_ARCHIVE"] ?? "\(root)/.build/rust/release/libloom_ffi.a"
// SwiftPM links with --sysroot, where clang reads no SDK version, so the app would be stamped with its deployment
// target and macOS would draw it as an app of that older system. -isysroot stamps the SDK it is built with.
let developer = environment["DEVELOPER_DIR"] ?? "/Applications/Xcode.app/Contents/Developer"
let sdk = "\(developer)/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk"

let package = Package(
    name: "Loom",
    platforms: [.macOS(.v26)],
    targets: [
        .target(
            name: "LoomCoreFFI",
            linkerSettings: [
                .unsafeFlags([archive]),
                .linkedLibrary("iconv"),
                .linkedFramework("Foundation"),
                .linkedFramework("LocalAuthentication"),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
            ]
        ),
        .target(name: "LoomCore", dependencies: ["LoomCoreFFI"], swiftSettings: [.swiftLanguageMode(.v5)]),
        .executableTarget(
            name: "Loom",
            dependencies: ["LoomCore"],
            swiftSettings: [
                .swiftLanguageMode(.v6),
                .defaultIsolation(MainActor.self),
                .enableUpcomingFeature("NonisolatedNonsendingByDefault"),
                .enableUpcomingFeature("InferIsolatedConformances"),
            ],
            linkerSettings: [.unsafeFlags(["-Xclang-linker", "-isysroot", "-Xclang-linker", sdk]), .linkedFramework("IOKit")]
        ),
        .testTarget(name: "LoomTests", dependencies: ["Loom"]),
    ]
)
