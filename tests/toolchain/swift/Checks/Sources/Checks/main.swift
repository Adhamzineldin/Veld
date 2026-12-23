import Foundation

let arguments = Array(CommandLine.arguments.dropFirst())
guard let group = arguments.first else {
    print("usage: Checks <group> [arguments]")
    exit(2)
}

if group == "vectors" {
    // The output is data: nothing else is printed.
    try printVectors(arguments[1], arguments[2])
    exit(0)
}

do {
    switch group {
    case "wire": try checkWire(arguments[1])
    case "values": try checkValues()
    case "equality": try checkEquality()
    default: throw Failure("unknown group \(group)")
    }
    print("\(group) ok (\(Tally.shared.count) checks)")
} catch {
    print("\(group) failed: \(error)")
    exit(1)
}
