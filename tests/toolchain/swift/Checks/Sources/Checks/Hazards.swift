import Foundation
import Hazards

/// Reserved words, a recursive model and names that clash with Swift's own.
func checkHazards() throws {
    let inner = WeirdAPI.Error(message: "inner")
    var outer = WeirdAPI.Error(message: "outer", cause: inner)
    outer.cause?.message = "changed"
    try expectEqual(outer.canonical(), #"{"cause":{"message":"changed"},"message":"outer"}"#)
    try expectEqual(try WeirdAPI.Error.decode(text: outer.canonical()), outer)
    try expectEqual(WeirdAPI.Status.allCases.count, 9)
    try expectEqual(WeirdAPI.Status.default.rawValue, "default")
    let value = WeirdAPI.Value.err(outer)
    try expectEqual(try WeirdAPI.Value.decode(value.json()), value)
}
