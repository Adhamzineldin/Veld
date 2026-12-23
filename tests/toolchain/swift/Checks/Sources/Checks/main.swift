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

// The tests give a group two minutes.
Tally.shared.watch(100)
do {
    switch group {
    case "wire": try checkWire(arguments[1])
    case "values": try checkValues()
    case "equality": try checkEquality()
    case "orders": try await checkOrders(arguments[1])
    case "platform": try await checkPlatform(arguments[1])
    case "streams": try await checkStreams(arguments[1])
    case "sockets": try await checkSockets(arguments[1])
    case "reconnect": try await checkReconnect(arguments[1])
    case "offline": try checkOffline(arguments[1])
    case "sse": try checkSse(arguments[1])
    case "requests": try await checkRequests()
    case "nested": try await checkNested()
    case "cleanup": try await checkCleanup()
    default: throw Failure("unknown group \(group)")
    }
    print("\(group) ok (\(Tally.shared.count) checks)")
} catch {
    print("\(group) failed: \(error)")
    exit(1)
}
