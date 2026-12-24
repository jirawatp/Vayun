// swift-tools-version:5.9
// The macOS screen stream helper for bridge/openskydive_bridge/screen_stream.py. Build: scripts/build-screen-stream.sh
import PackageDescription

let package = Package(
    name: "vayun-screen-stream",
    platforms: [.macOS(.v14)],
    targets: [
        .target(name: "CShim", path: "Sources/CShim"),
        .executableTarget(name: "vayun-screen-stream", dependencies: ["CShim"],
                          path: "Sources/vayun-screen-stream"),
    ]
)
