# Platform features

Some things every service needs are about the caller, the time and the people who run it, and not about one request. Veld lets a contract state them, and the generated server enforces them in fixed places of its pipeline: who sees a field, whose data a request may touch, a record of every call, a limit on calls, a move that becomes due with time, a rule behind a flag, a deadline, a service level, messages in another language, and how long personal data is kept.

The normative text is [`spec/platform.md`](../../spec/platform.md); the generated names per language are in [`spec/targets/typescript.md`](../../spec/targets/typescript.md) sections 5j to 5l, [`java.md`](../../spec/targets/java.md) sections 16 to 18 and [`rust.md`](../../spec/targets/rust.md) sections 17 to 19.

**Status.** The Node, Java and Rust servers generate all of these (the saga, which is experimental, has [its own guide](sagas.md)). None of it has been run yet: the tests are written and compile, and the whole suite has not been run. Some of the specs still say "not implemented" at their top; the target specs are the newer text.

## What they share

- **Each is an annotation or a small piece of syntax, and optional.** A contract that uses none of them generates the bytes it generated before.
- **No setting turns the first four off.** Visibility, the tenant check, the audit log and rate limits are not output checks in the sense of the [output mode](rules.md#how-strict-the-server-is-about-its-own-answers): `audit` and `off` and `validate = false` do not switch them off. (The test handler is a different server: it has no limits and no deadlines, and it must never run in production.)
- **They need to know the caller.** Declare a `principal` ([policies](rules.md#policies-who-may-call)); your auth hook returns it with the generated type.
- **A generator that cannot enforce one refuses the contract** with `E0801`. It never ignores it.
- **What fails closed, and what does not**, is said under each feature. The two that fail open on purpose are the limiter and the audit hook: a limiter that is down must not take the service down with it, and a `500` after the handler has done its work would make the caller repeat it.

The first contract, used by the four features of the next sections, has a principal in a tenant:

```veld
model User {
  id: uuid
  roles: string[]
  tenantId: uuid @tenant
}

principal User

model Booking {
  id: uuid @readonly
  tenantId: uuid @tenant
  guestId: uuid
  total: decimal
  guestPhone?: string @visible(when: user.id == guestId || "support" in user.roles)
}

error AmountMismatch 409 {
  expected: decimal
}

model Payment {
  amount: decimal
}

@auth(bearer)
service Bookings at "/bookings" {
  /// A booking of the caller's tenant.
  get "/{id}" getBooking(id: uuid) -> Booking {
    fact booking: Booking = id
  }

  /// Pays for a booking: ten calls a minute per caller, and every call is recorded.
  @audited
  @limit(10, per: minute, by: user)
  post "/{id}/pay" payBooking(id: uuid, body: Payment) -> 200 Booking | AmountMismatch {
    fact booking: Booking = id
    require body.amount == booking.total else AmountMismatch { expected: booking.total }
  }
}
```

## Field visibility: `@visible`

`guestPhone` above has `@visible(when: ...)`. The expression reads the fields of the declaration, the caller under the name of the principal (`user`, or the name after `as`) and `now`.

- **The contract says** who sees the field. The field must be optional (`E1101`), because a client already handles its absence, and the package must declare a principal. An event may not reach a `@visible` field (`E1101`): a published event has no caller to decide for.
- **The server** drops the field from every value it sends to a caller: a response, a declared error, a stream item, a WebSocket message, at any depth. It does so after the output rules, so an `ensure` and the invariants see the whole value. It does not apply to what a caller sends.
- **The hook** is the auth hook that returns the principal. There is nothing else to implement.
- **Fails closed.** The field is dropped when the expression is false, **when it cannot be evaluated** (a division by zero), and when the request has no caller of that principal type: an `@auth(none)` endpoint, or a service whose principal is another model. `veld check` warns (`W1101`) about an endpoint that returns a field nobody can see there.
- An example states it with `field: absent` in the pattern after `ok`. `veld diff` calls adding `@visible` possibly breaking and removing it compatible.

## Tenancy: `@tenant`

`tenantId` in `User` and in `Booking` is `@tenant`. A model with one is **tenant-scoped**, and a service that loads or returns one must have a principal whose model has a `@tenant` field of the same type, and auth (`E1110`).

- **A `@tenant` field is set by the server and never by the caller.** A request does not carry it; you set it from the caller when you write the row.
- **A fact of another tenant is not found.** After a loader returns a fact, the server compares its tenant with the caller's: another tenant's record is `404 NotFound`, never `403`, so a caller cannot learn that it exists. The loader gets the caller in its context and should query by tenant; the check is there for the loader that does not.
- **A value of another tenant is never sent.** Before an answer is written, every tenant-scoped value in it, at any depth (a list, a page, a declared error, a stream item), is compared. A foreign one makes the answer `500 Internal` with no detail, and the hook `onRuleViolation` hears one event with the rule `veld:<package>/Booking.tenant@...`.
- **Fails closed.** A caller whose principal has no tenant (an optional `@tenant` field that is absent) has no tenant: every tenant-scoped fact is not found for it and every tenant-scoped value is refused. **There is no "every tenant" caller in this version**; staff who must see all tenants are not covered.
- An event with a `@tenant` field carries its value in the CloudEvents attribute `veldtenant`, and the handler's metadata has it. A consumer does not check it: it has no caller.

## The audit log: `@audited`

`payBooking` above is `@audited`: on an endpoint, or on a service for all its endpoints. It takes no argument. An audited WebSocket or streaming endpoint is `E0801`.

- **The server** calls your hook **once for every request that matched the endpoint**, whatever the outcome (a `401`, a `429` and a `422` included), after the outcome is known and before the response is written. The event has `operation`, `time` (the one clock reading of the request), `principal`, `outcome` (`status` and the error name), `parameters`, `facts`, `result`, `hidden` (what `@visible` dropped) and `redacted` (what `@pii` and `@secret` removed). It is plain data with the same members in every language, so where it goes is yours: a table, a log, a channel.
- **The hook** is `audit(event)`, required: in TypeScript `hooks.audit`, in Java a constructor parameter of `<Service>Hooks`, in Rust a trait method. A server without it does not start or does not compile.
- **Values of `@pii` and `@secret` fields never reach the event**: they are left out of `principal`, `parameters`, `facts` and `result`, and their paths are in `redacted`.
- **When the hook fails, the response is sent unchanged** and the failure goes to `onError` together with the event it could not record. The handler has already done its work, and a `500` would make the caller repeat it. **The hook cannot share the handler's transaction**: an application that needs the audit record and the state change to commit together writes the record in its handler.
- A replayed idempotent answer is audited too, and its `hidden` is empty: a stored answer does not keep what was dropped.

## Rate limits: `@limit`

`@limit(10, per: minute, by: user)` stands on an endpoint, or on a service as the default of its endpoints that do not stream. `per` is `second`, `minute`, `hour` or `day`; `by` is `user`, `tenant` or `ip`.

- **The server** counts each endpoint on its own, after authentication and before the middleware, so a refused call costs nothing more. A refused call is `429 TooManyRequests` with `retryAfter` in seconds in the body and in the `Retry-After` header.
- **The hooks.** A `limiter` with one operation, `take(key, limit, windowSeconds) -> { allowed, retryAfterSeconds }`; an `address` hook for `by: ip`, because only you know which proxy header to trust; and for `by: user` the **caller** hook, the one `@idempotent` uses (a text for the caller). A server that needs one of these and has none does not start. Without a limiter the server counts in a memory limiter and **says so once when it starts**: a memory limiter counts per process, so it is for tests and for one-process services.
- **Fails open.** When the limiter or one of its hooks fails, the call is allowed and the failure goes to `onError`.
- **A caller with no tenant** under `by: tenant` is counted together with every other such caller, so a limit is never skipped for them.
- **A client** that gets `429` with `retryAfter` waits that long and sends the same request once more, only for a `get` or an `@idempotent` endpoint, inside its own timeout: when the wait does not fit, it raises the typed `TooManyRequests` at once. `retryOnLimit: false` (`retryOnLimit(false)`, `retry_on_limit(false)`) turns the wait off.
- A limit cannot be stated in an example: no example is "the eleventh call". `veld diff` calls a new or lower limit possibly breaking.

## Timed moves, flags, deadlines and service levels

```veld
enum Status {
  pending,
  paid,
  cancelled,

  flow pending -> paid
  flow pending -> cancelled after hours(24)
  final paid, cancelled
}

model Booking {
  id: uuid @readonly
  status: Status = .pending
  pendingSince: datetime
  start: datetime
  end: datetime

  rule shortStay: end - start <= days(14)
    message "A stay is at most 14 days" when flag("shortStays")
}

@auth(none)
service Bookings at "/bookings" {
  /// Books a stay.
  post "/" createBooking(body: Booking) -> 201 Booking

  /// Cancels a booking that was not paid within a day.
  post "/{id}/expire" expireBooking(id: uuid) -> 200 Booking {
    fact booking: Booking = id
    transition booking.status: pending -> cancelled since booking.pendingSince
  }

  /// Answers within 2 seconds, or `504`.
  @timeout(seconds(2))
  @slo(p99: ms(300), errors: 0.1)
  get "/{id}" getBooking(id: uuid) -> Booking {
    fact booking: Booking = id
  }
}

example "a long stay is refused while the flag is on" {
  given flag "shortStays"
  createBooking(body: { start: "2026-06-01T00:00:00Z", end: "2026-07-01T00:00:00Z" })
    -> ValidationError
}

example "the same stay is accepted while the flag is off" {
  createBooking(body: { start: "2026-06-01T00:00:00Z", end: "2026-07-01T00:00:00Z" }) -> ok
}

example "an unpaid booking expires after a day" {
  given booking = { status: .pending, pendingSince: "2026-06-10T12:00:00Z" }
  at "2026-06-11T12:00:00Z"
  expireBooking(id: booking.id) -> ok
}

example "a booking that is not due yet is refused" {
  given booking = { status: .pending, pendingSince: "2026-06-10T12:00:00Z" }
  at "2026-06-11T11:59:59Z"
  expireBooking(id: booking.id) -> InvalidTransition
}
```

### Timed moves: `flow ... after`

`flow pending -> cancelled after hours(24)` makes that edge **timed**: a value that has been in `pending` for 24 hours may move to `cancelled`. Only a `transition` with `since` takes a timed edge, naming the `datetime` field that holds the time the value entered its state (`E0936` otherwise). Its guard also requires `now - since >= 24 hours`; a move that is not due answers `409 InvalidTransition` with the message `violates rule transition: not due`. A `since` in the future is not due. `veld check` prints the timed endpoints.

- **The contract keeps no timers.** The row that holds the state is the only truth. The generated server **asks you which moves are due** and runs each through the ordinary pipeline, policies and rules included: you implement `<Service>DueLoaders`, one method per timed endpoint, answering the parameters of up to `limit` calls whose value entered the state at or before `before` (`where status = 'pending' and pending_since <= :before`), and call `run<Service>DueMoves(impl, hooks, options)` from an interval, a cron job or a worker (`<Service>DueMoves.run` in Java, `run_<service>_due_moves` in Rust). It answers a report per endpoint: how many ran, moved, were refused and failed.
- **Hook.** `timer.principal`, the caller the application gives its own timer (`timer(...)` in Java, `timer_principal` in Rust). The policies judge it like any caller. A timed endpoint that has auth and no timer principal makes the run fail before any loader is called. A due run is neither limited nor audited: it is the server calling itself.
- **The guard is not atomic.** Running the runner twice, or on two machines at once, is safe exactly as far as your handler's conditional write is: the handler writes only if the row is still in the state the check found (`UPDATE ... WHERE status = 'pending'`), as for any [transition](rules.md#state-machines-which-moves-are-legal). A move another request made first is counted as refused, which is expected.
- Every generated type of the machine has `timedMoves()` (the source, the target and the milliseconds), so an app can show "expires in 3 hours".

### Flags: `when flag("name")`

A rule behind a flag exists only while the flag is on. The suffix goes at the end of an invariant, a `require`, an `ensure`, a `permit`, a `forbid` or a one-edge `flow`. A flag name is 1 to 64 characters, `A-Z a-z 0-9 _ . -`, starting with a letter.

- **The hook** is a flag provider with one operation, `isOn(name, context)`, where the context has the principal, the caller's tenant text and the operation signature. A server whose contract uses flags requires it: `hooks.flags` in TypeScript, `FlagProvider` in Rust, a flag provider in Java. A memory provider is generated for tests (`MemoryFlagProvider`, `Flags.Memory` in Java).
- **One reading per request**: the server asks for each flag at most once per request and uses that answer until the response is sent.
- **Off** means the statement is not there: not evaluated, not reported.
- **When the provider fails, the statement that restricts applies and the one that grants does not**: an invariant, a `require`, an `ensure` and a `forbid` count as on; a `permit` and a `flow` count as off. The failure goes to `onError`.
- A client has no provider: it skips flagged invariants in its local check, and `can<Endpoint>` takes an optional function from flag name to boolean.
- An example turns a flag on with `given flag "shortStays"`; a flag it does not name is off. `veld check` ends its summary with the flags the workspace uses. `veld diff` calls a new statement that restricts and is flagged possibly breaking, "breaking once the flag is on".

### Deadlines: `@timeout`

`@timeout(seconds(2))` stands on an endpoint or a service, a duration of at most an hour, not on a stream. The server answers `504 DeadlineExceeded` when the pipeline has not answered in time, and the request context has the `deadline` (and, in TypeScript, an `AbortSignal`; `ctx.expired()` in Java). **A handler that writes must watch the deadline itself**: the server cannot stop a handler it does not own, so in TypeScript the handler runs on and its answer is dropped, in Java it also gets one interrupt, and what it already wrote stays written. In Rust the future is dropped at its next `.await`, with the same result for what was written. The answer of a request that hit its deadline is not stored for an idempotency key. A generated client uses the deadline as its default timeout.

### Service levels: `@slo` and `veld export slo`

`@slo(p99: ms(300), errors: 0.1)` states an objective: `p50`, `p90`, `p95` or `p99` is a duration within which that share of requests answers, and `errors` is the percent of requests allowed to end in a `5xx`. **The contract only states the objective.** Generated code measures; it does not alert, shed load or refuse a request.

The server calls the optional `metrics` hook once for every request that matched an endpoint of the service, when the answer is ready, with a value named like the OpenTelemetry HTTP metric: `http.server.request.duration`, in seconds, and attributes such as `http.route`, `http.response.status_code`, `veld.service`, `veld.endpoint` and `veld.operation`. A failing hook is ignored. You export it to your metrics system.

`veld export slo -o slo.yaml` writes one OpenSLO v1 file, one `SLO` per stated objective, with a 28-day rolling window and Prometheus queries over that metric (`http_server_request_duration_seconds_bucket` and `_count`, selected by `veld_operation`). The file is yours. A latency objective whose threshold is not a bucket boundary of your histogram is yours to fix. A workspace without `@slo` is `E0803`.

## Messages in other languages

A member may have a directory `messages` next to its contracts, with one TOML file per language (`ar.toml`, `fr.toml`, `pt-br.toml`; the name is a lower-case language tag, or the file is `E1301`):

```toml
# messages/ar.toml
"bookings/NewBooking.atMost30Days" = "لا يمكن أن تتجاوز الإقامة ثلاثين يوما"
"veld/not-permitted" = "غير مسموح"
```

- **The key** of a rule is its id without the `veld:` and without the `@hash`: `<package>/<Decl>.<rule>` for an invariant, `<package>/<Service>.<endpoint>.<name>` for a named `require` or `ensure`, `<package>/<Policy>.forbid<n>` for the n-th `forbid`, and four fixed keys: `veld/transition`, `veld/transition-not-due`, `veld/version`, `veld/not-permitted`. The key does not change when the expression changes. Every unnamed `require` of an endpoint shares one key, so name a statement to translate it on its own.
- **The server** reads `Accept-Language` once per request and takes its entries in order of quality; the first entry for which a catalog exists wins (`pt-BR` matches `pt-br` and then `pt`; `pt` does not match `pt-br`; `*` and `q=0` are skipped). It writes the message of every violation and of a `Forbidden` in that language, and adds `Content-Language` when at least one message came from a catalog. A message the catalog lacks keeps the contract's text. Every violation then also has `messageKey`.
- **A client** gets the catalogs as data (`messages.ar`), and the violations of its local check carry `messageKey`, so an app can show its own language without asking the server.
- Without catalogs nothing changes: no `messageKey`, no header, the same bytes. `veld check` warns about a catalog key no rule has (`W1301`) and about a rule with a message that a catalog lacks (`W1302`). The texts of validation issues are not translated: an issue has a `code`, and a client translates by it. An evaluation error has its key and is not translated.
- A stored idempotent answer is replayed in the language of the request that stored it.

## Retention: `@retain` and `veld export retention`

```veld
@retain(days(30), since: checkedOutAt, then: anonymize)
model Guest {
  id: uuid @readonly
  name: string @pii
  phone?: string @pii
  checkedOutAt?: datetime
}

@auth(bearer)
service Guests at "/guests" {
  /// Returns a guest.
  get "/{id}" getGuest(id: uuid) -> Guest
}
```

`@retain(days(30), since: checkedOutAt, then: anonymize)` says personal data of a `Guest` is kept 30 days from `checkedOutAt`, then anonymized (or `then: delete`). The duration is a whole number of days. `anonymize` needs at least one `@pii` field. A value without the `since` field is kept.

- **Veld does not delete anything.** It knows no database. The server gets a **plan** (the model, the milliseconds, the `since` field, `delete` or `anonymize`, and for `anonymize` the wire names of the `@pii` fields) and an interface you implement, `RetentionJobs`, with `delete(model, before)` and `anonymize(model, before, fields)`, each answering how many values it changed.
- **The runner**, `run<Target>Retention(jobs, options)` (`runApiRetention` for the target `api`; `Retention.run<Target>Retention(jobs)` in Java; `run_<target>_retention(&jobs, RetentionOptions { now })` in Rust), calls one job per entry with `before = now - duration` and answers the counts. You run it from a job. A failure of one entry does not stop the others and is in the report.
- **`veld export retention -o INVENTORY.md`** writes the data inventory as Markdown: every model with a `@pii` or `@secret` field, those fields, how long it is kept and what happens then, or "kept without limit", and where it travels (the endpoints and events that can contain it):

```text
### `Guest`

- Personal data: `name`, `phone`
- Kept: 30 days after `checkedOutAt`, then anonymized (`name`, `phone`)
- Travels:
  - `GET /bookings/guests/{id}` (`Bookings.getGuest`)
```

- **The lint `L0017`** (`pii-without-retention`) warns about a model with a `@pii` field and no `@retain`. `veld diff` calls adding `@retain` or shortening it possibly breaking, because what was kept without limit is now due.
- This is not a deletion guarantee, and it is not compliance with any regulation. It reaches only what your jobs reach; your logs and backups are yours.

## What fails closed, in one table

| Feature | When something goes wrong |
|---|---|
| Visibility | The field is not sent: false, an evaluation error and no caller all drop it |
| Tenancy | A fact of another tenant is `404`; a value of another tenant is `500` and never sent; a caller with no tenant owns nothing |
| A policy argument that cannot be evaluated | `403 Forbidden` |
| Flags | A failing provider keeps the statements that restrict and drops those that grant |
| Rate limits | **Open**: a failing limiter or hook lets the call through and goes to `onError` |
| The audit log | **Open**: a failing hook does not change the answer; `onError` hears the event |
| A missing hook (store, caller, audit, address, flags, timer) | The server does not start, or does not compile |

## What is not done

- Nothing here has been run.
- Redaction in captures and audit events, and the rule that no message repeats a value, are covered by written tests that have not been run. A capture still contains whatever the caller sent in the fields that are not `@pii` or `@secret` ([testing with examples](testing.md)).
- The saga is [experimental](sagas.md).
