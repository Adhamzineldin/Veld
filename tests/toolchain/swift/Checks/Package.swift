// swift-tools-version: 5.9

import PackageDescription

// The generated packages are written next to this one by crates/emitters/swift/tests/toolchain.rs.
let modules = [
    "Contracts", "Hazards", "Orders", "OrdersCopy", "Vectors",
]

let package = Package(
    name: "Checks",
    platforms: [.iOS(.v15), .macOS(.v12)],
    dependencies: modules.map { .package(path: "../packages/\($0)") },
    targets: [
        .executableTarget(
            name: "Checks", dependencies: modules.map { .product(name: $0, package: $0) })
    ],
    swiftLanguageVersions: [.v5, .version("6")]
)
