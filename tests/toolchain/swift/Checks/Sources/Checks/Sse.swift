import Foundation

@testable import Contracts

/// The parser against `tests/wire/streaming/sse.json`, in the chunks of the table and byte by byte.
func checkSse(_ path: String) throws {
    let golden = try Json.parse(readText(path))
    let rows = golden["parse"]?.arrayValue ?? []
    try expect(rows.count >= 10, "the table was found")
    for row in rows {
        let name = row["name"]?.stringValue ?? ""
        let chunks = (row["chunks"]?.arrayValue ?? []).compactMap(\.stringValue).map { Data($0.utf8) }
        let expected = (row["events"]?.arrayValue ?? []).map { event in
            SseEvent(event["event"]?.stringValue, event["data"]?.stringValue, event["id"]?.stringValue)
        }
        try expectEqual(parse(chunks), expected, name)
        try expectEqual(parse(chunks.flatMap { $0.map { Data([$0]) } }), expected, "\(name), byte by byte")
    }
}

private struct SseEvent: Equatable {
    let event: String
    let data: String
    let id: String

    init(_ event: String?, _ data: String?, _ id: String?) {
        self.event = event ?? "message"
        self.data = data ?? ""
        self.id = id ?? ""
    }
}

private func parse(_ chunks: [Data]) -> [SseEvent] {
    var parser = SseParser()
    return chunks.flatMap { parser.push($0) }.map { SseEvent($0.event, $0.data, $0.id) }
}
