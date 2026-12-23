import Foundation
import Orders
import OrdersCopy

/// Two packages generated separately have different types with the same signatures.
func checkEquality() throws {
    let json = #"{"id":"11111111-1111-4111-8111-11111111111A","email":"a@b.co","display_name":"Ada"}"#
    let ours = try Orders.IamAPI.User.decode(text: json)
    let theirs = try OrdersCopy.IamAPI.User.decode(text: json)
    try expectEqual(Orders.IamAPI.User.sig, OrdersCopy.IamAPI.User.sig)
    try expectEqual(ours.canonical(), theirs.canonical())
    try expect(Orders.same(ours, ours), "a value is itself")
}
