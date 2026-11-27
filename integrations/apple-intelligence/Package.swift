// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "UnbrowseAppleIntelligence",
    platforms: [
        .macOS(.v14),
    ],
    products: [
        .library(
            name: "UnbrowseAppleIntelligence",
            targets: ["UnbrowseAppleIntelligence"]
        ),
        .executable(
            name: "unbrowse-apple",
            targets: ["unbrowse-apple"]
        ),
        .executable(
            name: "UnbrowseIntents",
            targets: ["UnbrowseIntents"]
        ),
    ],
    targets: [
        .target(
            name: "UnbrowseAppleIntelligence",
            path: "Sources/UnbrowseAppleIntelligence",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
        .executableTarget(
            name: "unbrowse-apple",
            dependencies: ["UnbrowseAppleIntelligence"],
            path: "Sources/unbrowse-apple",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
        .executableTarget(
            name: "UnbrowseIntents",
            dependencies: ["UnbrowseAppleIntelligence"],
            path: "Sources/UnbrowseIntents",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
        // Works with standalone macOS Command Line Tools (no Xcode/XCTest required) as well as full Xcode.
        .executableTarget(
            name: "unbrowse-apple-tests",
            dependencies: ["UnbrowseAppleIntelligence"],
            path: "Tests/SelfTest",
            swiftSettings: [
                .swiftLanguageMode(.v6),
            ]
        ),
    ]
)
