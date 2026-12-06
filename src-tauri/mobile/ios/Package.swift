// swift-tools-version:5.5
import PackageDescription

let package = Package(
    name: "tauri-plugin-sendit-mobile",
    platforms: [.iOS(.v15)],
    products: [
        .library(name: "tauri-plugin-sendit-mobile", type: .static, targets: ["tauri-plugin-sendit-mobile"])
    ],
    dependencies: [.package(name: "Tauri", path: "../.tauri/tauri-api")],
    targets: [
        .target(name: "tauri-plugin-sendit-mobile", dependencies: [.byName(name: "Tauri")], path: "Sources")
    ]
)
