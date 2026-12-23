package veldtest

import gen.ca.orders.CreateOrder
import gen.ca.orders.Money
import gen.ca.orders.Order
import gen.ca.orders.OrderFilter
import gen.ca.orders.Payment
import gen.ca.runtime.Json
import gen.ca.runtime.Veld
import java.io.File
import java.math.BigDecimal

/** `tests/wire/jcs.json` and `tests/wire/models.json`: the canonical bytes every target produces. */
object Golden {
    private val models = mapOf<String, (String) -> String>(
        "Money" to { Money.toJson(Money.fromJson(it)) },
        "CreateOrder" to { CreateOrder.toJson(CreateOrder.fromJson(it)) },
        "Order" to { Order.toJson(Order.fromJson(it)) },
        "OrderFilter" to { OrderFilter.toJson(OrderFilter.fromJson(it)) },
        "Payment" to { Payment.toJson(Payment.fromJson(it)) },
    )

    private fun text(case: Json.Obj, key: String) = (case[key] as Json.Str).value

    @JvmStatic
    fun main(args: Array<String>) {
        for (file in listOf("jcs.json", "models.json")) {
            val cases = (Json.parse(File(args[0], file).readText()) as Json.Arr).items
            for (item in cases) {
                val case = item as Json.Obj
                val input = checkNotNull(case["input"])
                val what = "$file: ${text(case, "name")}"
                val found = when (text(case, "kind")) {
                    "json" -> input.canonical()
                    "model" -> models.getValue(text(case, "decl"))(input.canonical())
                    else -> throw AssertionError("$what: unknown kind")
                }
                equal(text(case, "canonical"), found, what)
            }
            println("$file: ${cases.size} cases")
        }
        numbers()
        refused()
        println("golden ok")
    }

    private fun numbers() {
        equal("""{"amount":"1.50","currency":"USD"}""", Veld.canonical(Money(BigDecimal("1.50"), "USD")), "decimal text")
        equal("""{"amount":"0.0000001","currency":"USD"}""", Veld.canonical(Money(BigDecimal("1E-7"), "USD")), "plain decimal")
        thrown<IllegalArgumentException>("NaN") { Json.of(Double.NaN).canonical() }
        thrown<IllegalArgumentException>("a value without identity") { Veld.canonical("x") }
    }

    /** What a decoder must not accept. */
    private fun refused() {
        for (text in listOf("", "{", "[1,]", "{\"a\":1,}", "01", "nul", "\"\\x\"", "\"\t\"", "1 2", "+1", ".5", "1.", "\"\\ud800")) {
            thrown<RuntimeException>("the text $text") { Json.parse(text) }
        }
        thrown<gen.ca.runtime.VeldTransportError>("a missing member") { Money.fromJson("""{"amount":"1"}""") }
        thrown<gen.ca.runtime.VeldTransportError>("a wrong type") { Money.fromJson("""{"amount":1,"currency":"USD"}""") }
        thrown<gen.ca.runtime.VeldTransportError>("an unknown arm") { Payment.fromJson("""{"kind":"cash"}""") }
        equal("USD", Money.fromJson("""{"amount":"1","currency":"USD","more":[1]}""").currency, "unknown members are ignored")
        val deep = "[".repeat(100_000)
        thrown<RuntimeException>("very deep text") { Json.parse(deep) }
    }
}
