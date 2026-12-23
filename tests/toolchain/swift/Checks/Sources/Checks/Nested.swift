import Contracts
import Foundation

private let secret = "server-only"
private let row = #"{"price":5,"qty":2,"size":"LARGE","stamp":{"note":"n"}}"#
private let gift = #"{"kind":"gift","to":"ada","wrap":true}"#
private let rowArm = #"{"kind":"row","price":5,"qty":2,"size":"LARGE","stamp":{"note":"n"}}"#

/// What only the server sets, and defaults, at every depth of a request and of an answer.
func checkNested() async throws {
    try await checkServerSet()
    try await checkDefaults()
}

/// The full values hold everything a client must not send, as a value the server gave does.
private func checkServerSet() async throws {
    let id = UUID()
    let fullRow = NestedAPI.Row(
        id: id, price: 5, qty: 2, size: .large, stamp: .init(by: secret, note: "n"), total: 987)
    let fullGift = NestedAPI.Extra.gift(.init(code: secret, to: "ada", wrap: true))
    func basket(_ inside: NestedAPI.Basket?) -> NestedAPI.Basket {
        .init(
            id: id, owner: id, title: "t", stamp: .init(by: secret, note: "s"), rows: [fullRow],
            named: ["a": fullRow], extras: [fullGift, .row(fullRow)], inside: inside, sum: 987)
    }
    func text(_ inside: String) -> String {
        #"{"extras":[\#(gift),\#(rowArm)],\#(inside)"named":{"a":\#(row)},"rows":[\#(row)],"stamp":{"note":"s"},"title":"t"}"#
    }
    let whole = try await sent { try await $0.save(.init(body: .init(basket(basket(nil))))) }
    try expectEqual(whole, text(#""inside":\#(text("")),"#), "a model with every shape")
    let list = try await sent { try await $0.saveRows(.init(body: [.init(fullRow)])) }
    try expectEqual(list, "[\(row)]", "a list")
    let map = try await sent { try await $0.saveNamed(.init(body: ["g": .init(fullGift), "r": .init(.row(fullRow))])) }
    try expectEqual(map, #"{"g":\#(gift),"r":\#(rowArm)}"#, "a map")
    let union = try await sent { try await $0.saveExtra(.init(body: .init(fullGift))) }
    try expectEqual(union, gift, "a union")

    let transport = FakeTransport { _ in VeldResponse(status: 204) }
    _ = try? await client(transport).find(.init(query: .init(.init(shop: secret, text: "a", size: .large))))
    try expectEqual(
        transport.requests.get().first?.url.absoluteString, "http://x/baskets/find?size=LARGE&text=a", "a query object")

    let sockets = FakeSockets()
    let talk = try client(sockets).talk()
    try await talk.send(.init(fullGift))
    try await talk.send(.init(.row(fullRow)))
    try await eventually("both messages") { sockets.sent.get().count == 2 }
    try expectEqual(sockets.sent.get(), [gift, rowArm], "WebSocket messages")
    talk.close()
}

private func checkDefaults() async throws {
    let plain = NestedAPI.Basket.Input(
        stamp: .init(), rows: [.init(price: 1)], named: [:], extras: [.gift(.init(to: "a"))])
    let defaults =
        #"{"extras":[{"kind":"gift","to":"a","wrap":false}],"named":{},"#
        + #""rows":[{"price":1,"qty":1,"size":"small"}],"stamp":{"note":"none"},"title":"basket"}"#
    try expectEqual(try await sent { try await $0.save(.init(body: plain)) }, defaults, "defaults are sent")

    let id = UUID()
    let row = #"{"id":"\#(id.uuidString.lowercased())","price":1,"total":1}"#
    let rows = try await answered(200, "[\(row)]") { try await $0.saveRows(.init(body: [])) }
    let want = NestedAPI.Row(id: id, price: 1, qty: 1, size: .small, stamp: nil, total: 1)
    try expectEqual(rows, [want], "missing fields of a row")
    let text =
        #"{"id":"\#(id)","owner":"\#(id)","stamp":{"by":"a"},"rows":[\#(row)],"named":{"k":\#(row)},"#
        + #""extras":[{"kind":"gift","code":"c","to":"a"},{"kind":"row","id":"\#(id)","price":1,"total":1}],"sum":1}"#
    let basket = try await answered(200, text.lowercased()) { try await $0.save(.init(body: plain)) }
    let whole = NestedAPI.Basket(
        id: id, owner: id, title: "basket", stamp: .init(by: "a", note: "none"), rows: [want], named: ["k": want],
        extras: [.gift(.init(code: "c", to: "a", wrap: false)), .row(want)], inside: nil, sum: 1)
    try expectEqual(basket, whole, "missing fields at every depth")

    let problem =
        #"{"type":"\#(NestedAPI.Full.sig)","title":"Full","status":409,"operation":null,"data":{"row":\#(row)}}"#
    let full = try await expectError(NestedAPI.Full.self, "an error") {
        try await answered(409, problem) { try await $0.save(.init(body: plain)) }
    }
    try expectEqual(full.data.limit, 10, "a missing field of an error")
    try expectEqual(full.data.row, want, "a model in an error")

    // `spec/language.md` 5.3: an absent field is absent; `null` is a value, which only `json` has.
    for field in ["qty", "size", "stamp"] {
        let null = #"[{"id":"\#(id)","price":1,"total":1,"\#(field)":null}]"#
        try await expectError(VeldTransportError.self, "`\(field)` is null") {
            try await answered(200, null) { try await $0.saveRows(.init(body: [])) }
        }
    }
}

private func client(_ transport: any VeldTransport) -> BasketsClient {
    BasketsClient(ClientOptions(baseURL: "http://x", bearer: { "t" }, transport: transport))
}

/// The body `call` sends; the answer does not matter here.
private func sent<T>(_ call: (BasketsClient) async throws -> T) async throws -> String {
    let transport = FakeTransport { _ in VeldResponse(status: 204) }
    _ = try? await call(client(transport))
    guard let body = transport.requests.get().first?.body else { throw Failure("no request was sent") }
    return String(decoding: body, as: UTF8.self)
}

private func answered<T>(_ status: Int, _ text: String, _ call: (BasketsClient) async throws -> T) async throws -> T {
    try await call(client(FakeTransport { _ in VeldResponse(status: status, body: Data(text.utf8)) }))
}
