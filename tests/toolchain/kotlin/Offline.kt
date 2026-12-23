package veldtest

import gen.book.bookings.Booking
import gen.book.bookings.BookingsClient
import gen.book.bookings.CreateRequest
import gen.book.runtime.ClientOptions
import gen.book.runtime.ContractMismatch
import gen.book.runtime.Json
import gen.book.runtime.Violation
import gen.book.veld.ValidationError
import java.io.File
import java.math.BigDecimal
import java.time.Duration
import java.time.Instant
import java.util.UUID

/** What a client decides without its server: rules, policies, states and messages. */
object Offline {
    private val id = UUID.fromString("00000000-0000-4000-8000-0000000000aa")
    private val other = UUID.fromString("00000000-0000-4000-8000-0000000000bb")

    @JvmStatic
    fun main(args: Array<String>) {
        val wire = File(args[0])
        rules(Json.parse(File(wire, "rules/problem.json").readText()) as Json.Obj)
        policies()
        states()
        timed()
        flags()
        audited()
        derived()
        serverSet()
        messages(gen.msg.runtime.Json.parse(File(wire, "messages/cases.json").readText()) as gen.msg.runtime.Json.Obj)
        println("offline ok")
    }

    /** The error of a local check is the error the server sends, member by member. */
    private fun rules(golden: Json.Obj) {
        val bad = Booking(Instant.parse("2026-01-02T00:00:00Z"), Instant.parse("2026-01-01T00:00:00Z"), 11)
        var digest: String? = null
        Stub { seen, socket ->
            val announced = digest?.let { arrayOf("Veld-Rules" to it) } ?: emptyArray()
            socket.reply(201, seen.body, *announced)
        }.use { stub ->
            val told = ArrayList<ContractMismatch>()
            val client = BookingsClient(ClientOptions(stub.url, onContractMismatch = { told.add(it) }))
            equal(bad, client.createBlocking(CreateRequest(bad)), "sent: this server has not said which rules it runs")
            val good = bad.copy(end = bad.start.plusSeconds(1), guests = 2)
            digest = "other"
            client.createBlocking(CreateRequest(good))
            val own = told.single().clientDigest
            digest = own
            client.createBlocking(CreateRequest(good))
            val before = stub.seen.size
            val e = thrown<ValidationError>("a violated rule") { client.createBlocking(CreateRequest(bad)) }
            equal(before, stub.seen.size, "nothing was sent")
            check(e.isLocal, "this client raised it")
            equal(golden["data"]?.canonical(), e.veldCanonical(), "the data of the server's answer")
            equal(golden["operation"], Json.of(e.op), "the operation")
            val sent = (golden["violations"] as Json.Arr).items.map { it as Json.Obj }
            equal(sent.map { it["rule"] to it["message"] }, e.violations.map { Json.of(it.rule) to Json.of(it.message) }, "the violations")
            equal(sent.map { it["path"] to it["fields"] }, e.violations.map { v -> Json.of(v.path) to Json.array(v.fields.map { Json.of(it) }) }, "where")
            equal(e.violations.map { it.rule }, Booking.check(bad).map { it.rule }, "the companion says the same")

            // A server with other rules decides for itself, and the caller hears of it once.
            digest = "other"
            client.createBlocking(CreateRequest(good))
            client.createBlocking(CreateRequest(good))
            equal(1, told.size, "one report for one set of rules")
            equal(ContractMismatch("Bookings", own, "other"), told.single(), "whose")
            equal(bad, client.createBlocking(CreateRequest(bad)), "sent, because the server may think otherwise")
            digest = own
            client.createBlocking(CreateRequest(good))
            thrown<ValidationError>("the same rules again") { client.createBlocking(CreateRequest(bad)) }

            val lax = BookingsClient(ClientOptions(stub.url, checkRules = false))
            equal(bad, lax.createBlocking(CreateRequest(bad)), "checkRules = false")
        }
        // Violations of an answer are typed too.
        Stub { _, socket -> socket.reply(422, golden.canonical()) }.use { stub ->
            val client = BookingsClient(ClientOptions(stub.url, checkRules = false))
            val e = thrown<ValidationError>("refused by the server") { client.createBlocking(CreateRequest(bad)) }
            equal(Booking.check(bad).map(Violation::rule), e.violations.map(Violation::rule), "the violations of an answer")
            check(!e.isLocal, "the server raised it")
        }
        val draft = Json.obj("guests" to Json.of(11))
        equal(listOf("party"), Booking.checkDraft(draft).map { it.rule.substringAfter('.').substringBefore('@') }, "a draft")
    }

    private fun policies() {
        val price = BigDecimal("10.00")
        val booking = gen.endpoints_policies.endpoints_policies.Booking(id, id, price)
        fun user(who: UUID, vararg roles: String, suspended: Boolean = false) =
            gen.endpoints_policies.endpoints_policies.User(who, roles.toList(), suspended)
        val manage = { user: gen.endpoints_policies.endpoints_policies.User ->
            gen.endpoints_policies.endpoints_policies.manageBookingVerdict(user, booking)
        }
        check(manage(user(id)).permitted, "the guest")
        check(manage(user(other, "support")).permitted, "support")
        equal("not permitted", manage(user(other)).message, "another user")
        equal("A suspended account cannot manage bookings", manage(user(id, "support", suspended = true)).message, "forbid beats permit")
        check(!gen.endpoints_policies.endpoints_policies.manageBooking(user(other), booking), "as a Boolean")
        val service = gen.endpoints_policies.endpoints_policies.BookingsClient
        check(service.canPayBooking(booking, user(id)), "the guest may pay")
        check(!service.canGetBooking(booking, user(id)), "every `allow` must permit")
        check(service.canGetBooking(booking, user(id, "member")), "both permit")
    }

    private fun states() {
        val status = gen.endpoints_transitions.endpoints_transitions.Status.PENDING
        val paid = gen.endpoints_transitions.endpoints_transitions.Status.PAID
        val done = gen.endpoints_transitions.endpoints_transitions.Status.CHECKED_IN
        equal(listOf("paid", "cancelled"), status.nextStates().map { it.wire }, "after pending")
        check(status.canTransition(paid) && !status.canTransition(done), "one step only")
        check(done.isFinal && done.nextStates().isEmpty() && !paid.isFinal, "final states")
        val booking = gen.endpoints_transitions.endpoints_transitions.Booking(id, total = BigDecimal("50"))
        val service = gen.endpoints_transitions.endpoints_transitions.BookingsClient
        check(service.canPayBooking(booking) && !service.canPayBooking(booking.copy(status = paid)), "paid once")
        check(service.canCancelBooking(booking.copy(status = paid)) && !service.canCancelBooking(booking.copy(status = done)), "cancel")
        check(!service.canCheckIn(booking) && service.canCheckIn(booking.copy(status = paid)), "check in")
    }

    private fun timed() {
        val moves = gen.endpoints_timed.endpoints_timed.BookingStatus.timedMoves()
        equal(
            listOf("cancelled" to Duration.ofHours(24).toMillis(), "expired" to Duration.ofHours(48).toMillis()),
            moves.map { it.to.wire to it.millis },
            "the moves that wait",
        )
    }

    private fun flags() {
        val room = gen.platform_p2_flags.platform_p2_flags.Room(id, open = true, capacity = 1)
        val live = room.copy(phase = gen.platform_p2_flags.platform_p2_flags.Phase.LIVE)
        fun user(vararg roles: String) = gen.platform_p2_flags.platform_p2_flags.User(id, roles.toList())
        val service = gen.platform_p2_flags.platform_p2_flags.RoomsClient
        val on = { names: Set<String> -> { name: String -> name in names } }
        check(!service.canBookRoom(room, user("beta")), "a flagged permit without flags")
        check(service.canBookRoom(room, user("beta"), on(setOf("betaDesk"))), "with its flag")
        check(!service.canBookRoom(room, user("staff", "suspended")), "a flagged forbid without flags")
        check(service.canBookRoom(room, user("staff", "suspended"), on(emptySet())), "with its flag off")
        check(!service.canArchiveRoom(live, user("staff"), on(emptySet())), "a flagged move with its flag off")
        check(service.canArchiveRoom(live, user("staff"), on(setOf("archiving"))), "with its flag on")
        check(!service.canBookRoom(room, user("beta")) { error("the provider failed") }, "a failed provider grants nothing")
        check(!service.canBookRoom(room, user("staff", "suspended")) { error("the provider failed") }, "and restricts")
    }

    /** An audited rule is the server's to watch: a client neither refuses nor reports. */
    private fun audited() {
        val party = gen.rollout_rollout.rollout_rollout.Party(id, 7)
        equal(0, gen.rollout_rollout.rollout_rollout.Party.checkRequest(party).size, "an audited rule")
        Stub { seen, socket -> socket.reply(201, seen.body) }.use { stub ->
            val client = gen.rollout_rollout.rollout_rollout.AuditClient(gen.rollout_rollout.runtime.ClientOptions(stub.url))
            equal(party, client.bookBlocking(gen.rollout_rollout.rollout_rollout.BookRequest(party)), "sent")
        }
    }

    private fun derived() {
        val cart = gen.derived_shop.derived_shop.Cart(
            items = listOf(gen.derived_shop.derived_shop.Line(3, 2), gen.derived_shop.derived_shop.Line(1, 4)),
            coupon = 4,
        )
        val full = gen.derived_shop.derived_shop.Cart.derive(cart)
        equal(listOf(6, 4, 10, 6), listOf(full.items[0].total, full.items[1].total, full.subtotal, full.payable), "computed")
        equal(0, gen.derived_shop.derived_shop.Cart.checkRequest(cart).size, "a good cart")
        val broken = gen.derived_shop.derived_shop.Cart.checkRequest(cart.copy(coupon = 11))
        equal(listOf("the coupon is larger than the cart"), broken.map { it.message }, "a rule that reads a computed field")
        val forged = cart.copy(coupon = 11, payable = 1)
        equal(1, gen.derived_shop.derived_shop.Cart.checkRequest(forged).size, "a value for a computed field counts for nothing")
        Stub { seen, socket -> socket.reply(201, seen.body) }.use { stub ->
            val client = gen.derived_shop.derived_shop.ShopClient(
                gen.derived_shop.runtime.ClientOptions(stub.url, bearer = { "good" }),
            )
            equal(cart, client.createCartBlocking(gen.derived_shop.derived_shop.CreateCartRequest(full)), "the echo")
            check("payable" !in stub.seen.single().body, "a computed field is not sent: ${stub.seen.single().body}")
        }
    }

    /** Read-only and tenant fields never leave the client. */
    private fun serverSet() {
        val draft = gen.readonly_drafts.readonly_drafts.Draft(id, "t")
        Stub { seen, socket -> socket.reply(201, """{"id":"$id","title":"${seen.body.length}"}""") }.use { stub ->
            val drafts = gen.readonly_drafts.readonly_drafts.DraftsClient(gen.readonly_drafts.runtime.ClientOptions(stub.url))
            drafts.createBlocking(gen.readonly_drafts.readonly_drafts.CreateRequest(draft))
            equal("""{"title":"t"}""", stub.seen.last().body, "a read-only field")
        }
        Stub { _, socket -> socket.reply(200, """{"id":"$id","tenantId":"$other","title":"t","open":true}""") }.use { stub ->
            val tenants = gen.platform_p1_tenancy.platform_p1_tenancy.TenantsClient(
                gen.platform_p1_tenancy.runtime.ClientOptions(stub.url, bearer = { "good" }),
            )
            val booking = gen.platform_p1_tenancy.platform_p1_tenancy.Booking(id, other, "t", true)
            val back = tenants.createBookingBlocking(gen.platform_p1_tenancy.platform_p1_tenancy.CreateBookingRequest(booking))
            equal("""{"id":"$id","open":true,"title":"t"}""", stub.seen.last().body, "a tenant field")
            equal(other, back.tenantId, "but it is read")
        }
    }

    private fun messages(golden: gen.msg.runtime.Json.Obj) {
        val catalogs = gen.msg.bookings.messageCatalogs
        fun gen.msg.runtime.Json?.text(): String? = (this as? gen.msg.runtime.Json.Str)?.value
        val rows = { key: String -> (golden[key] as gen.msg.runtime.Json.Arr).items.map { it as gen.msg.runtime.Json.Obj } }
        equal(setOf("ar", "pt-br"), catalogs.languages, "the languages")
        for (row in rows("headers")) {
            val chosen = gen.msg.runtime.MessageCatalogs.chooseLanguage(row["header"].text(), catalogs.languages)
            equal(row["language"].text(), chosen, "Accept-Language: ${row["header"].text()}")
        }
        for (row in rows("messages")) {
            val key = checkNotNull(row["key"].text())
            val language = gen.msg.runtime.MessageCatalogs.chooseLanguage(row["header"].text(), catalogs.languages)
            val found = catalogs.text(language, key, checkNotNull(row["default"].text()))
            equal(row["text"].text() to row["language"].text(), found.text to found.language, "$key in ${row["header"].text()}")
        }
        val late = Instant.parse("2026-01-02T00:00:00Z")
        val booking = gen.msg.bookings.Booking(id, revision = 1, start = late, end = late, total = BigDecimal.ONE)
        val violation = gen.msg.bookings.Booking.check(booking).single()
        equal("A booking must end after it starts", violation.message, "the text of the contract")
        equal("ar", catalogs.textOf(violation, "ar-EG, en;q=0.5").language, "in Arabic")
        equal(violation.message, catalogs.textOf(violation, "fr").text, "no such catalog")
        println("messages: ${rows("headers").size} headers, ${rows("messages").size} messages")
    }
}
