# Sagas (experimental)

> **Experimental.** A server gets a saga only with the target option `sagas = "experimental"`, and the feature stays behind that option until its crash tests have been run for the target. **Nothing here has been run yet.** The orchestrators of the Node, Java and Rust servers are written, with tests that stop them after every save and resume them, and none of those tests has been run. Do not put a saga on a path that moves money until they have.

A saga is an endpoint whose implementation Veld generates: a list of calls to other endpoints, each with an optional call that undoes it. If a step fails, the calls that succeeded are undone in reverse order. The normative text is [`spec/platform.md`](../../spec/platform.md) sections 17 to 21; the generated names are in [`spec/targets/typescript.md`](../../spec/targets/typescript.md) section 5m, [`java.md`](../../spec/targets/java.md) section 19 and [`rust.md`](../../spec/targets/rust.md) section 20.

## Turn it on

```toml
[server.options]
sagas = "experimental"
```

Without the option, a contract with a `saga post` endpoint among the server's own services stops `veld generate` with `E0801` at the endpoint. Any other value of the option is `E0802`. A server that only calls a service that has a saga needs nothing, and neither does a client.

## The contract

```veld
model Order {
  roomId: string
  amount: int
}

model HoldBody {
  roomId: string
}

model ChargeBody {
  amount: int
}

model Hold {
  id: string
  bookingId: string
}

model Charge {
  id: string
}

model Booking {
  id: string
}

error RoomFull 409 {
  capacity: int
}

error PaymentDeclined 402 {
  reason: string
}

/// Rooms of the hotel.
@auth(bearer)
service Rooms at "/rooms" {
  @idempotent
  post "/hold" hold(body: HoldBody) -> Hold | RoomFull

  @idempotent
  post "/release/{id}" release(id: string) -> 204
}

/// Payments of the hotel.
@auth(bearer)
service Payments at "/payments" {
  @idempotent
  post "/charge" charge(body: ChargeBody) -> Charge | PaymentDeclined

  @idempotent
  post "/refund/{id}" refund(id: string) -> 204 | NotFound

  @idempotent
  post "/confirm/{id}" confirm(id: string) -> Booking | NotFound
}

@auth(bearer)
service Shop at "/shop" {
  /// Hold the room, charge the card, confirm the booking.
  saga post "/book" book(body: Order) -> Booking | RoomFull | PaymentDeclined {
    step hold = Rooms.hold(body: { roomId: body.roomId }) compensate Rooms.release(id: hold.id)
    step charge = Payments.charge(body: { amount: body.amount })
      compensate Payments.refund(id: charge.id)
    step confirm = Payments.confirm(id: hold.bookingId)
    timeout minutes(5)
  }
}

example "a declined payment releases the room" {
  given step hold = { id: "h-1", bookingId: "b-1" }
  given step charge = PaymentDeclined { reason: "funds" }
  key "k-1"
  book(body: { roomId: "r-1", amount: 100 }) -> PaymentDeclined
  expect compensated hold
}
```

- `saga post "/book"` declares an endpoint of `Shop`. It has **no method in the service interface you implement**: the generated orchestrator is its implementation.
- A **step** calls an endpoint of a service this service consumes (`consumes` in `veld.toml`), or of its own service. Its arguments are written as in an example: named, and expressions over the saga's parameters and the results of earlier steps, each under its step's name (`hold.id`). A value for a model parameter is written `{ field: value }`.
- **`compensate`** names the call that undoes the step. It may read the saga's parameters, earlier steps and its own step.
- The **result** of the saga is the value of its last step, whose type must be the saga's success type.
- **`timeout`** is required: a positive constant duration, the time from the start within which the last step must have answered.
- **Every call is retried, so every call must be safe to repeat.** The endpoint of every step and every `compensate` must be `@idempotent` (`E1202`). The orchestrator sends the key `<saga id>.<step>` for a step and `<saga id>.<step>.undo` for its compensation.
- **A saga endpoint is itself `@idempotent(required: true)`**, implicitly: the caller's key, in its scope, is the saga's id. A caller that lost its connection sends the same request again and gets the stored answer, or `409 Conflict` while the saga still runs. A generated client sees an ordinary `post` with a required idempotency key.
- The prelude gains `error SagaFailed 502 { step: string, compensated: bool }`, which a saga declares implicitly.
- `E1201`: a step names a service that is not consumed, an endpoint that does not exist, a stream or `ws` endpoint, or arguments that do not fit. `E1203`: the saga is not well formed (two steps with one name, an expression that reads a later step, a last step of the wrong type, a missing `timeout`). `W1201`: a step that is not the last has no `compensate`, so once it has run the saga cannot be undone past it. A `duration` argument is `E0801` in every generator. Endpoint rules cannot stand on a saga.
- A saga in a server that enforces tenancy is `E0801`: the answer of a saga is what a step answered, and is not checked for the caller's tenant.

The examples state what each call answers and what must have happened (the run above is offline, with no network):

```text
$ veld test
ok   a declined payment releases the room
```

`given step s = <value | Error { ... } | unavailable>` and `given undo s = <ok | Error { ... } | unavailable>` script an answer (`unavailable` never answers); a step the example does not state answers a filled-in success. `expect compensated a, b` names the steps undone, in order; `expect stuck` says the saga ended stuck. `veld test --live` skips a saga example and says so, and `--fuzz` leaves a saga endpoint alone: its steps call other services.

## What the orchestrator does

One saga instance runs its steps in order and saves its state after every answer.

1. **Start.** The request passes authentication, the middleware, validation and the idempotency lookup, and the state is saved as `running`.
2. **A step.** The call is made through the generated client of that service. A success is saved and the next step starts. **A declared error** of the step's endpoint (any answer below 500 that is not a success) fails the step for good, and it is not retried. **No answer, or a `5xx`,** is tried again after 200 ms, doubling up to 5 seconds, until it answers or the deadline passes.
3. **The arguments of a call are built before the call.** An argument that cannot be built (a division by zero) fails the step at once, with no call, and the saga is compensated.
4. **Failing.** The state is saved as `compensating`, and the `compensate` calls of the steps that succeeded run in reverse order; a step without one is skipped. A step whose call got no answer may have happened: the orchestrator first learns what it did by repeating that call with the same key, for as long as the saga's `timeout` again. A compensation that gets no answer is retried the same way.
5. **Stuck.** A compensation that answers a declared error, or runs out of time, ends the saga as **`stuck`**: it needs a person. The hook `onSagaStuck(state)` is called, and the state stays in the store.
6. **The answer.**

| How it ended | State | The caller gets |
|---|---|---|
| Every step succeeded | `completed` | the last value, with the saga's success status |
| Undone after a declared error that is one of the saga's own declared errors | `compensated` | that error, as the step answered it |
| Undone after anything else | `compensated` | `502 SagaFailed` with the step and `compensated: true` |
| A compensation failed | `stuck` | `502 SagaFailed` with `compensated: false` |

## The store and the claim

**A saga does not use the idempotency store: the saga store is its record.** You implement `SagaStore` over your database; a memory store (`MemorySagaStore`) is generated for tests, and it loses everything when the process ends.

```text
create(state) -> created | exists        save(state)          load(id) -> state | none
unfinished(limit) -> [state]             claim(id, owner, untilMs) -> bool
```

- The saga's id is the caller's key in its scope. The saved state holds the fingerprint of the request. `create` is atomic: it decides whether this request starts the saga or finds one. Another fingerprint, or a key sent to another saga of the same service, is `409 Conflict`; a saga that is still `running` or `compensating` is `409 Conflict`; an ended saga sends its saved answer again, `SagaFailed` included, with `Veld-Idempotent-Replay: true`.
- The state is plain data in wire form with the same members in every language, so a store shared by processes of different targets reads it the same way.
- **`claim` gives one orchestrator the saga for a time.** The one that starts a saga claims it right after `create`, a resumer claims before it runs one, and each renews its claim before every call. An orchestrator whose renewal is refused stops at once, saving nothing more. So one saga runs in one orchestrator at a time, also across processes. A store that cannot claim atomically may run a call twice, which the keys make harmless.
- **After a crash**, `resume<Service>Sagas(hooks, options)` (`<Service>Sagas.resume(hooks)` in Java, `resume_<service>_sagas(hooks, &ResumeOptions)` in Rust) asks the store for the sagas that are `running` or `compensating`, claims each, and goes on where the saved state ends. A `running` saga before its deadline repeats the step that has no saved answer, which is safe because its key is the same; one past its deadline fails. Run it when the server starts and on an interval.

**Whose credentials a step carries.** Every step call and every compensation is made by the clients **you** gave the orchestrator, with the credentials you configured in them: the service's own. The caller's credentials are never forwarded, because a saga that is resumed after a crash has none. So the idempotency key of a step has the same scope on the first attempt and on every later one. If the services a step calls scope their keys by caller, give the orchestrator's clients one stable identity.

## The hooks

| | TypeScript | Java | Rust |
|---|---|---|---|
| The store | `hooks.sagas.store` (`<Service>SagaHooks`: `store`, `clients`, `onSagaStuck?`, `options?`) | `SagaHooks<<Target>Clients>(store, clients, onSagaStuck, options)` | `type SagaStore` and `saga_store()` |
| The clients | `hooks.sagas.clients`, the `Clients` that `createClients` builds | `<Target>Clients`, from [the runtime config](runtime-config.md) | `saga_clients()`, `runtime_config::clients(...)` |
| Stuck | `onSagaStuck` | `onSagaStuck` | `on_saga_stuck` |
| Resume | `resume<Service>Sagas` | `<Service>Sagas.resume` | `resume_<service>_sagas` |

Every service a saga calls, its own service included, gets a client and a `services.<service>.url` setting like a consumed one. A server whose only keyed endpoints are sagas is not asked for an idempotency store. In Java **a saga runs inside its request**: the thread that serves it waits for the answer, up to the saga's `timeout` and longer when a compensation is retried, so give a saga a short `timeout` on a server that must not hold a thread that long. `@timeout`, `@limit`, `@audited` and `@slo` work on a saga endpoint; `@timeout` bounds the request, and the saga goes on, so the same key then answers `409` still running, or the saved answer.

The test handler (`testing = true`) does not serve saga endpoints.

## What a saga is not

It is not a transaction. Between a step and its compensation other requests see the step's effect. A compensation is a new action that can fail, which is why `stuck` exists and is reported instead of hidden. Steps over channels are not in this version: every step is an HTTP call.

## What is not done

- **No test of this has been run**, and the crash tests that would end the experimental status are the ones that stop the orchestrator after every save and resume it, for each target, with two resumers on one store.
- Steps over channels, and sagas over events.
- Atomic claims across processes depend on your store.
