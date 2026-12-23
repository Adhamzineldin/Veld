import Foundation
import Orders

/// tests/wire/jcs.json and tests/wire/models.json.
func checkWire(_ dir: String) throws {
    let types: [String: any VeldValue.Type] = [
        "Money": OrdersAPI.Money.self, "CreateOrder": OrdersAPI.CreateOrder.self,
        "Payment": OrdersAPI.Payment.self, "Order": OrdersAPI.Order.self,
        "OrderFilter": OrdersAPI.OrderFilter.self,
    ]
    for file in ["jcs.json", "models.json"] {
        for golden in try Json.parse(readText("\(dir)/\(file)")).arrayValue ?? [] {
            let name = golden["name"]?.stringValue ?? ""
            let canonical = golden["canonical"]?.stringValue
            guard let input = golden["input"] else { throw Failure("\(name): no input") }
            if golden["kind"] == "json" {
                try expect(input.canonicalText == canonical, "\(name): \(input.canonicalText)")
            } else if let type = types[golden["decl"]?.stringValue ?? ""] {
                let value = try type.decode(input)
                try expect(value.canonical() == canonical, "\(name): \(value.canonical())")
                try expectEqual(value.validate(), [], name)
            } else {
                throw Failure("\(name): no type for it")
            }
        }
    }
    try expect(Tally.shared.count > 15, "the goldens were found")
}
