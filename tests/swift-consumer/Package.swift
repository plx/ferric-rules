// swift-tools-version: 6.0
import PackageDescription
let package = Package(
    name: "Consumer", platforms: [.macOS(.v15), .iOS(.v18)],
    dependencies: [.package(path: "../Ferric")],
    targets: [.executableTarget(name: "Consumer", dependencies: [.product(name: "Ferric", package: "ferric")], resources: [.copy("Resources")])],
    swiftLanguageModes: [.v6]
)
