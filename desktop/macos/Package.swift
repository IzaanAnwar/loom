// swift-tools-version: 6.0
import Foundation
import PackageDescription

let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().path
let archive = ProcessInfo.processInfo.environment["LOOM_RUST_ARCHIVE"]
    ?? "\(root)/.build/rust/release/libloom_ffi.a"

let package = Package(
    name: "Loom",
    platforms: [.macOS(.v15)],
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
        .executableTarget(name: "Loom", dependencies: ["LoomCore"], swiftSettings: [.swiftLanguageMode(.v5)]),
    ]
)
