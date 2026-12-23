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

    var count: Int { lock.withLock { checks } }

    func add() { lock.withLock { checks += 1 } }
}

func expect(_ condition: Bool, _ what: String, line: Int = #line, file: String = #fileID) throws {
    Tally.shared.add()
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
        Tally.shared.add()
        return error
    } catch {
        throw Failure("\(file):\(line): \(what): got \(error), expected \(type)")
    }
    throw Failure("\(file):\(line): \(what): no error, expected \(type)")
}

func readText(_ path: String) throws -> String {
    String(decoding: try Data(contentsOf: URL(fileURLWithPath: path)), as: UTF8.self)
}
