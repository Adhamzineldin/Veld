import Foundation

/// A check that did not hold.
struct Failure: Error, CustomStringConvertible {
    let description: String

    init(_ description: String) {
        self.description = description
    }
}

/// How many checks ran, so a group that checked nothing is visible.
final class Tally: @unchecked Sendable {
    static let shared = Tally()
    private let lock = NSLock()
    private var checks = 0
    private var last = "none"

    var count: Int { lock.withLock { checks } }

    func add(_ place: String) {
        lock.withLock {
            checks += 1
            last = place
        }
    }

    /// Ends the program with the place of the last check when it takes longer than `limit` seconds.
    func watch(_ limit: UInt64) {
        Task.detached {
            try? await Task.sleep(nanoseconds: limit * 1_000_000_000)
            print("stuck after \(self.count) checks, the last one at \(self.lock.withLock { self.last })")
            exit(1)
        }
    }
}

func expect(_ condition: Bool, _ what: String, line: Int = #line, file: String = #fileID) throws {
    Tally.shared.add("\(file):\(line)")
    if !condition { throw Failure("\(file):\(line): \(what)") }
}

func expectEqual<T: Equatable>(
    _ actual: T, _ expected: T, _ what: String = "", line: Int = #line, file: String = #fileID
) throws {
    try expect(actual == expected, "\(what): got \(actual), expected \(expected)", line: line, file: file)
}

/// Runs `body`, which must throw an `E`, and returns the error.
@discardableResult
func expectError<E: Error, T>(
    _ type: E.Type, _ what: String = "", line: Int = #line, file: String = #fileID,
    _ body: () async throws -> T
) async throws -> E {
    do {
        _ = try await body()
    } catch let error as E {
        Tally.shared.add("\(file):\(line)")
        return error
    } catch {
        throw Failure("\(file):\(line): \(what): got \(error), expected \(type)")
    }
    throw Failure("\(file):\(line): \(what): no error, expected \(type)")
}

func readText(_ path: String) throws -> String {
    String(decoding: try Data(contentsOf: URL(fileURLWithPath: path)), as: UTF8.self)
}

#if canImport(FoundationNetworking) && compiler(<6.0)
    extension NSLock {
        /// The open Foundation has it since Swift 6.
        func withLock<T>(_ body: () throws -> T) rethrows -> T {
            lock()
            defer { unlock() }
            return try body()
        }
    }
#endif

/// Whether `URLSession` has WebSockets here. The Foundation of Swift 5.9 for Linux is built without
/// them (spec/targets/swift.md section 7).
#if canImport(FoundationNetworking) && compiler(<6.0)
    let hasWebSockets = false
#else
    let hasWebSockets = true
#endif
