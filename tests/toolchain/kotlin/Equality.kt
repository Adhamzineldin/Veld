package veldtest

import gen.ca.orders.Money
import gen.ca.orders.OutOfStock
import gen.ca.runtime.Veld
import gen.ma.shop.AlphaClient
import gen.ma.shop.AlphaFetchRequest
import gen.ma.shop.BetaClient
import gen.ma.shop.BetaFetchRequest
import gen.ma.shop.Gone
import gen.ma.shop.Item
import gen.ma.shop.Thing
import java.math.BigDecimal

/**
 * Equality across separately generated packages (spec/ir.md section 5.4): `gen.ca` and `gen.cb` come
 * from one contract, `gen.cc` from one whose `OutOfStock` changed, `gen.cd` from a package with
 * another name; `gen.ma` and `gen.mb` have two models with the same fields.
 */
object Equality {
    @JvmStatic
    fun main(args: Array<String>) {
        errors()
        models()
        services(args[0], args[1])
        println("equality ok")
    }

    private fun errors() {
        val a = OutOfStock(OutOfStock.Data("X"))
        val b = gen.cb.orders.OutOfStock(gen.cb.orders.OutOfStock.Data("X"))
        check(Veld.same(a, b) && gen.cb.runtime.Veld.same(b, a), "the same error of two packages")
        check(a.equals(b) && b.equals(a), "equals agrees")
        equal(a.hashCode(), b.hashCode(), "so does hashCode")
        check((b as Any) !is OutOfStock, "the classes differ, which is why `is` does not see it")
        check(OutOfStock.matches(b) && gen.cb.orders.OutOfStock.matches(a), "matches does")
        check(!Veld.same(a, gen.cb.orders.OutOfStock(gen.cb.orders.OutOfStock.Data("Y"))), "other data")

        val changed = gen.cc.orders.OutOfStock(gen.cc.orders.OutOfStock.Data("X", "w"))
        check(!Veld.same(a, changed) && !OutOfStock.matches(changed), "a changed shape is another error")
        val moved = gen.cd.warehouse.OutOfStock(gen.cd.warehouse.OutOfStock.Data("X"))
        check(!Veld.same(a, moved) && !OutOfStock.matches(moved), "an error of another package")
        check(!OutOfStock.matches(RuntimeException("x")) && !OutOfStock.matches(null), "other values")

        val defaulted = gen.ca.orders.Throttled(gen.ca.orders.Throttled.Data())
        val given = gen.cb.orders.Throttled(gen.cb.orders.Throttled.Data(30))
        check(Veld.same(defaulted, given), "a default counts as its value")
        check(!Veld.same(defaulted, gen.cb.orders.Throttled(gen.cb.orders.Throttled.Data(31))), "another value does not")
    }

    private fun models() {
        val item = Item("x")
        val thing = Thing("x")
        equal(item.veldCanonical(), thing.veldCanonical(), "the same bytes")
        check(!Veld.same(item, thing) && !Veld.same(item, gen.mb.shop.Thing("x")), "but another declaration")
        check(Veld.same(item, gen.mb.shop.Item("x")), "the same declaration of another package")
        check(Veld.same(item, Item.fromJson("""{"id":"x"}""")), "decoded and constructed")
        val gone = Gone(Gone.Data("x"))
        equal(item.veldCanonical(), gone.veldCanonical(), "the same data")
        check(!Veld.same(item, gone) && !Veld.same(gone, item), "an error is no model")
        check(!Veld.same(item, "x") && !Veld.same("x", item) && !Veld.same(item, null), "values without identity")
        check(Veld.same(listOf(item, thing), listOf(gen.mb.shop.Item("x"), gen.mb.shop.Thing("x"))), "lists")
        check(!Veld.same(listOf(item), listOf(item, item)), "lists of another length")
        check(Veld.same(mapOf("a" to item), mapOf("a" to gen.mb.shop.Item("x"))), "maps")
        val money = Money(BigDecimal("1.50"), "USD")
        check(Veld.same(money, gen.cb.orders.Money(BigDecimal("1.50"), "USD")), "a decimal")
        check(!Veld.same(money, gen.cb.orders.Money(BigDecimal("1.5"), "USD")), "the text of a decimal counts")
        check(Veld.same(gen.ca.orders.Status.PAID, gen.cb.orders.Status.PAID), "enums")
    }

    /** Two services raise the same error; who raised it is part of the error. */
    private fun services(alpha: String, beta: String) {
        val a = thrown<Gone>("alpha") {
            AlphaClient(gen.ma.runtime.ClientOptions(alpha)).fetchBlocking(AlphaFetchRequest("x"))
        }
        val b = thrown<Gone>("beta") {
            BetaClient(gen.ma.runtime.ClientOptions(beta)).fetchBlocking(BetaFetchRequest("x"))
        }
        val other = thrown<gen.mb.shop.Gone>("alpha, by the other package") {
            gen.mb.shop.AlphaClient(gen.mb.runtime.ClientOptions(alpha)).fetchBlocking(gen.mb.shop.AlphaFetchRequest("x"))
        }
        check(gen.ma.runtime.Veld.same(a, other), "one service, two clients")
        check(!gen.ma.runtime.Veld.same(a, b), "two services")
        check(Gone.matches(a) && Gone.matches(b), "the declaration")
        check(Gone.matches(a, AlphaClient) && Gone.matches(other, AlphaClient), "raised by Alpha")
        check(!Gone.matches(a, BetaClient) && !Gone.matches(b, AlphaClient), "not by the other")
    }
}
