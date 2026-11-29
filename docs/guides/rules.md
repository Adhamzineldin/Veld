# Business rules in the contract

A rule is a statement about your data that must always be true. In Veld the contract states it, and the generated code enforces it on the server and checks it early in the client. You write it once.

This guide uses the [`examples/bookings`](../../examples/bookings) project. It is a small hotel-booking service, and the first sections show its contract and code, which run. The sections on `@version`, `@idempotent`, derived fields and `@pii` use small contracts of their own, and are newer (see [what is not done](#what-is-not-done)). The full language is in [`spec/rules.md`](../../spec/rules.md).

## Why a rule lives in the contract

Without rules, the same check is written three times: in the server handler, in the web form, and in the mobile app. The three copies drift apart. A rule in the contract has one source. The server cannot forget it, and the client uses the same one.

Rules are plain boolean expressions. They have no side effects and always finish, so every generator can enforce them the same way.

## Invariants: rules about one value

An invariant is a rule inside a model. It must hold for every value of that model.

```veld
model NewBooking {
  roomId: uuid
  guests: int @min(1)
  start: datetime
  end: datetime

  rule endAfterStart: end > start
    message "The stay must end after it starts"
  rule atMost30Days: end - start <= days(30)
    message "A stay is at most 30 days"
}
```

`@min(1)` is a constraint on one field. A `rule` can compare several fields. The `message` is what a person sees; without it the message is `violates rule <name>`.

### What happens when one is violated

**On the server.** The generated handler checks the request body before your code runs. A body that breaks a rule gets `422 ValidationError`. The problem document lists the issues as before, and adds a `violations` list:

```json
{ "title": "ValidationError", "status": 422,
  "data": { "issues": [ { "path": "body", "code": "rule", "message": "The stay must end after it starts" } ] },
  "violations": [ { "rule": "veld:bookings/NewBooking.endAfterStart@ada6a4114a0970df",
                    "path": "body", "fields": ["end", "start"],
                    "message": "The stay must end after it starts" } ] }
```

`fields` names the fields the rule reads. A client can show the message next to them.

**In the client.** Before it sends a request, the generated client runs the same rules on the body. A request that breaks one is **not sent**. The call throws a `ValidationError` with `local = true` and the `violations`:

```ts
try {
  await client.createBooking({ body });
} catch (e) {
  if (ValidationError.matches(e)) {
    console.log(e.local);       // true: nothing was sent
    console.log(e.violations);  // [{ rule, path, fields, message }]
  }
}
```

A violation that comes back from the server has the same `violations` and `local = false`. Turn the local check off with `new BookingsClient({ baseUrl, rules: false })`.

You can also check a value yourself. Every model that has rules has `NewBooking.check(value)`, which returns the violations, and `NewBooking.partial(draft)`, which skips a rule that needs a field the draft does not have yet.

**In a form.** `useFormRules` runs `partial` on what the user has typed and groups the messages by field:

```tsx
import { NewBooking } from '@veld/web';
import { useFormRules } from '@veld/web/bookings/react';

const rules = useFormRules(NewBooking, draft);   // draft: what has been typed so far
rules.messages.end;     // ['The stay must end after it starts'] while the dates are wrong
rules.valid;            // true when the draft has no violations yet
```

An incomplete draft is not invalid: until the user picks a departure, `endAfterStart` has nothing to compare and is skipped. Keep the draft in state as a new object on every change. See `examples/bookings/web/src/BookingForm.tsx`.

## Endpoint rules: `fact`, `require`, `ensure`

Some rules need more than the request. Booking a room depends on the room. An endpoint block can load that data and state its rules:

<!-- excerpt: examples/bookings/contracts/bookings.veld -->
```veld
post "/" createBooking(body: NewBooking) -> 201 Booking | RoomFull | RoomClosed {
  fact room: Room = body.roomId
  allow MayBook(user)
  require not room.closed else RoomClosed
  require body.guests <= room.capacity else RoomFull { capacity: room.capacity }
  require notInPast: body.start >= now
    message "A booking cannot start in the past"
  ensure keepsRoom: result.roomId == body.roomId
  ensure keepsGuests: result.guests == body.guests
  ensure belongsToCaller: result.guestId == user.id
  ensure startsPending: result.status == .pending
}
```

(`allow` says who may call. It comes [below](#policies-who-may-call).)

- `fact room: Room = body.roomId` says: load a `Room` using this key. If there is none, the answer is `404 NotFound`.
- `require ... else Error` is a precondition. If it fails, the server answers the declared error. `RoomFull { capacity: room.capacity }` fills the error's data from the fact. The first failing `require` wins, in the order written.
- `require` without `else` answers `422 ValidationError` with a violation, like an invariant.
- `now` is the time of the request, read once, so a rule that uses it is testable.
- `ensure` is a promise about what your handler returns. If your code breaks it, that is a bug on the server, so the caller gets `500 Internal` with no detail. In the example, your handler may not change the number of guests, and the booking it returns must belong to the caller and start `pending`. `old(x)` in an `ensure` is the value `x` had before the handler ran.

### What you write after generating

Two things, and no checks.

**A loader per fact.** The generated `BookingsFactLoaders` has one method per fact (`room` and `booking`, the second for the sections below):

```ts
export function createLoaders(store: Store): BookingsFactLoaders {
  return {
    async room(key) {
      return store.rooms.get(key);   // undefined or null: the server answers 404
    },
    async booking(key) {
      return store.bookings.get(key);
    },
  };
}
```

**The handler.** It receives the request and the loaded facts, already checked:

```ts
async createBooking({ body, room }, ctx) {
  const booking: Booking = {
    id: randomUUID(),
    guestId: caller(ctx).id,
    roomId: body.roomId,
    guests: body.guests,
    start: body.start,
    end: body.end,
    total: price(room.nightly, body.start, body.end),
    status: 'pending',
  };
  store.bookings.set(booking.id, booking);
  return booking;
},
```

and the server mounts it with the loaders (and the auth hook, shown [below](#policies-who-may-call)):

```ts
createBookingsHandler(createService(store), {
  facts: createLoaders(store),
  auth: { bearer: authenticate },
})
```

This handler does not test the dates, the party size or whether the room is closed. The contract already did. If you find yourself writing such a check here, move it into the contract.

## State machines: which moves are legal

A cancelled booking must not become paid. Say which moves exist on the enum, and which move an endpoint makes:

<!-- excerpt: examples/bookings/contracts/bookings.veld -->
```veld
enum Status {
  pending,
  paid,
  checkedIn,
  cancelled,
  refunded,

  flow pending -> paid -> checkedIn
  flow pending -> cancelled
  flow paid -> cancelled
  flow paid -> refunded
  final checkedIn, cancelled, refunded
}

/// Pays for a booking. The amount must be the price.
post "/{id}/pay" payBooking(id: uuid, body: Payment) -> 200 Booking | AmountMismatch {
  fact booking: Booking = id
  allow ManageBooking(user, booking)
  transition booking.status: pending -> paid
  require body.amount == booking.total else AmountMismatch { expected: booking.total }
}

/// Cancels a booking that has not been used.
post "/{id}/cancel" cancelBooking(id: uuid) -> 200 Booking {
  fact booking: Booking = id
  allow ManageBooking(user, booking)
  transition booking.status: pending, paid -> cancelled
}
```

- `flow` lists the legal moves. A `final` state has no way out. `veld check` warns about a state you can get stuck in.
- `transition booking.status: pending -> paid` says this endpoint moves the booking from `pending` to `paid`. A list of sources (`pending, paid -> cancelled`) means any of them. If the loaded booking is in any other state, the server answers `409 InvalidTransition` with `field`, `from` and `to`, before your handler runs.
- When the endpoint returns the booking, the server also checks that your handler really moved it to `paid`.
- The check comes after the policies and before every `require`. A cancelled booking that is paid with the wrong amount is `InvalidTransition`, not `AmountMismatch`.

The examples state this. These two are in `examples/bookings/contracts/bookings.veld`:

<!-- excerpt: examples/bookings/contracts/bookings.veld -->
```veld
example "a paid booking cannot be paid again" {
  given booking = { guestId: "00000000-0000-4000-8000-0000000000aa", status: .paid, total: 179.00 }
  as { id: "00000000-0000-4000-8000-0000000000aa", roles: [], suspended: false }
  payBooking(id: booking.id, body: { amount: 179.00 })
    -> InvalidTransition { field: "status", from: "paid", to: "paid" }
}

example "the transition is checked before the amount" {
  given booking = { guestId: "00000000-0000-4000-8000-0000000000aa", status: .cancelled, total: 179.00 }
  as { id: "00000000-0000-4000-8000-0000000000aa", roles: [], suspended: false }
  payBooking(id: booking.id, body: { amount: 1.00 }) -> InvalidTransition { from: "cancelled" }
}
```

**This is a guard, not a lock.** Two requests can pass the check at the same moment. So the handler receives the move as data, and writes only if the booking is still where the check found it. This is `move` in `examples/bookings/server/src/service.ts`; the store is a `Map`, so the compare and the write cannot be separated here, but the shape is the one a database needs (`UPDATE ... WHERE id = $id AND status = $from`):

```ts
function move(store: Store, id: string, transition: veld.Transition<Status>): Booking {
  const current = store.bookings.get(id);
  if (current === undefined) throw new NotFound({ resource: 'booking' });
  if (current.status !== transition.from) {
    throw new InvalidTransition({ field: transition.field, from: current.status, to: transition.to });
  }
  const moved: Booking = { ...current, status: transition.to };
  store.bookings.set(id, moved);
  return moved;
}

// the handler:
async payBooking({ id, transition }) {
  return move(store, id, transition);
},
```

`transition` is `{ field: 'status', from: 'pending', to: 'paid' }`, typed with the enum. The handler does not check the amount or who the caller is: the contract did.

Clients get the same machine, to show only the buttons the server would accept:

```ts
Status.nextStates('pending');   // ['paid', 'cancelled']
Status.isFinal('refunded');     // true
```

## Policies: who may call

A policy says who may do something. It is written once and used by every endpoint that needs it:

<!-- excerpt: examples/bookings/contracts/bookings.veld -->
```veld
model User {
  id: uuid
  name: string
  roles: string[]
  suspended: bool
}

principal User

policy ManageBooking(user: User, booking: Booking) {
  permit when booking.guestId == user.id
  permit when "staff" in user.roles
  forbid when user.suspended
    message "A suspended account cannot manage bookings"
}

@auth(bearer)
service Bookings at "/bookings" {
  @auth(none)
  get "/rooms" listRooms() -> Room[]

  get "/{id}" getBooking(id: uuid) -> Booking {
    fact booking: Booking = id
    allow ManageBooking(user, booking)
  }
  // ...
}
```

- `principal User` says what a caller is. In an endpoint block the caller is `user`.
- A policy permits when at least one `permit` is true and no `forbid` is. A `forbid` always wins.
- `allow` runs after the request has been validated and the facts are loaded, and before the state check and every `require`. A denial is `403 Forbidden`, with the message of the `forbid` that was true, or `not permitted`.
- A record that does not exist is `404` before the policy is asked.
- The service says `@auth(bearer)`, so every endpoint needs a token. `listRooms` is public, and says so with `@auth(none)`.

The examples show the three kinds of answer, and the order:

<!-- excerpt: examples/bookings/contracts/bookings.veld -->
```veld
example "another guest does not see it" {
  given booking = { guestId: "00000000-0000-4000-8000-0000000000aa" }
  as { id: "00000000-0000-4000-8000-0000000000bb", roles: [], suspended: false }
  getBooking(id: booking.id) -> Forbidden { message: "not permitted" }
}

example "forbid beats permit: suspended staff is refused too" {
  given booking = { guestId: "00000000-0000-4000-8000-0000000000aa" }
  as { id: "00000000-0000-4000-8000-0000000000cc", roles: ["staff"], suspended: true }
  getBooking(id: booking.id) -> Forbidden { message: "A suspended account cannot manage bookings" }
}

example "the policy is asked before the transition" {
  given booking = { guestId: "00000000-0000-4000-8000-0000000000aa", status: .cancelled, total: 179.00 }
  as { id: "00000000-0000-4000-8000-0000000000bb", roles: [], suspended: false }
  payBooking(id: booking.id, body: { amount: 179.00 }) -> Forbidden
}
```

Your auth hook returns the caller, with the generated type (`Promise<User | null>`; `null` is a `401`). In the example it is a lookup in a table of demo tokens:

```ts
export async function authenticate(token: string): Promise<User | null> {
  return USERS[token] ?? null;
}

// in main.ts
createBookingsHandler(createService(store), {
  facts: createLoaders(store),
  auth: { bearer: authenticate },
})
```

A handler that needs to know the caller reads `ctx.principal`. It is typed `unknown`, so the example narrows it once:

```ts
function caller(ctx: veld.RequestContext): User {
  return ctx.principal as User;
}
```

The client gets the policy too. `canPayBooking` answers whether the server would let this call past its policies and its state check, so the app can hide a button the server would refuse. It never sends anything, and the server still decides. The booking list of the web app (`examples/bookings/web/src/BookingList.tsx`) shows a button only when the state machine has the move and the helper agrees:

```tsx
{Status.nextStates(b.status).map((next) => {
  const move = moves[next];
  if (move === undefined || !move.can(b)) return null;
  return (
    <button key={next} type="button" onClick={() => void act(b, next)}>
      {move.label}
    </button>
  );
})}
```

with, for example, `can: (b) => BookingsClient.canPayBooking(b, me)`. When a call is refused anyway (the booking moved in another window), the page shows the server's own words: the `message` of a `Forbidden`, the two states of an `InvalidTransition` (see `web/src/describe.ts`).

Say who may call every endpoint. `veld check` warns about an endpoint with no `@auth` at all; write `@auth(none)` when it is meant to be public.

## Examples and `veld test`

An `example` states what one call does:

<!-- excerpt: examples/bookings/contracts/bookings.veld -->
```veld
example "a room that sleeps two refuses three guests" {
  given room = { capacity: 2, closed: false }
  at "2026-06-01T00:00:00Z"
  createBooking(body: {
    roomId: room.id, guests: 3,
    start: "2026-06-10T00:00:00Z", end: "2026-06-12T00:00:00Z"
  }) -> RoomFull { capacity: 2 }
}
```

The example does not say who calls, so the principal is filled in too. The examples of the state machine and the policies above name the caller with `as { ... }`.

`veld test` runs every example without a server. It is also documentation that cannot go out of date. Run `veld test --live <url>` against the test server of your project to run them against your real handler. The test server, `--dry-run`, and what an example may leave out are in [testing with examples](testing.md). The test handler is generated only with `testing = true` on the server target, and it must never run in production.

## How strict the server is about its own answers

The server also checks what **it** sends: the invariants of the returned value and the `ensure` lines. The default, `strict`, answers `500 Internal` with no detail when your code returns something that breaks a rule. You choose another mode in the **runtime config** of the server, the third argument of the entry (see [the typed runtime config](runtime-config.md)); the hook that hears the violations is still one of the hooks:

```ts
createBookingsHandler(
  service,
  {
    facts: loaders,
    onRuleViolation: (event) => log.warn(event.rule, event.outcome, event.position),
  },
  { rules: { output: 'audit' } },     // 'strict' (default), 'audit' or 'off'
);
```

Java sets it with `.rulesOutput(RuleWalk.OutputMode.AUDIT)` on the builder of `<Target>Runtime`, Rust in the `rules.output` member of `<Target>Runtime`. Earlier builds took `rules: { output }` in the hooks; that member is gone.

| Mode | A broken rule in your own answer |
|---|---|
| `strict` | The caller gets `500 Internal`. The hook is called. |
| `audit` | The answer is sent unchanged. The hook is called. Use it to find violations in existing data before you enforce. |
| `off` | Not checked. |

The hook `onRuleViolation` also runs for rejected requests (`position: 'input'`). It is for logs and metrics. An exception inside it never changes the response.

## Rolling a rule out

A new rule can reject requests that were fine yesterday. Write `@rollout(audit)` before it and it is only watched: the server evaluates it exactly where it would, reports every violation to `onRuleViolation` with the outcome `audited`, and lets the request go on as if the rule held. Nobody is rejected, and an audited violation never appears in a response.

```veld
model Room {
  id: uuid
  capacity: int
}

model Booking {
  roomId: uuid
  guests: int

  @rollout(audit)
  rule smallParty: guests <= 6
    message "Parties of more than six need a call"
}

error RoomFull 409 {
  capacity: int
}

@auth(none)
service Bookings at "/bookings" {
  /// Books a room.
  post "/" createBooking(body: Booking) -> 201 Booking | RoomFull {
    fact room: Room = body.roomId
    @rollout(audit)
    require body.guests <= room.capacity else RoomFull { capacity: room.capacity }
    @rollout(audit)
    ensure result.guests == body.guests
  }
}
```

The annotation stands on an invariant (in a model, an error or an event), on a `require` and on an `ensure`, and nowhere else. An audited `require ... else RoomFull` never answers `RoomFull`. When the numbers show that nobody breaks the rule, delete the line: the rule is enforced from then on. Its id does not change, so the hook keeps counting the same rule.

What else changes while a rule is audited:

- `veld test` does not fail an example for an audited rule. It lists, under each example, the audited rules that example would violate.
- Generated clients do not check an audited rule, and the rules digest covers only the rules that reject. Adding or removing the annotation therefore changes the digest, and a client that was built before stops its local checks until you rebuild it.
- `veld diff` judges adding the annotation to a rule like removing the rule, and removing it like adding the rule. A rule that is new and audited is compatible.
- With `rules.output` set to `off` an audited rule of the server's own answer is not evaluated. In `strict` and `audit` it is, and it never turns into a `500`.

**Generated code.** The four built-in generators (Node, the TypeScript client, Java and Rust) evaluate an audited rule where the enforced one would be evaluated, report it to `onRuleViolation` with the outcome `audited`, and never reject. A generator that does not know `@rollout(audit)`, a plugin for example, stops `veld generate` with `E0801` at the rule, so a server never enforces a rule you meant to watch.

## Stale writes and retries: `@version` and `@idempotent`

Two annotations protect a write that arrives twice or too late. This is a separate small contract:

```veld
model Shelf {
  id: uuid
  name: string
  revision: long @version
}

model Rename {
  name: string
}

@auth(none)
service Shelves at "/shelves" {
  /// Renames a shelf. `If-Match` guards the write, and the key makes a retry safe.
  @idempotent
  put "/{id}" rename(id: uuid, body: Rename) -> 200 Shelf {
    fact shelf: Shelf = id
  }

  /// The key is required and travels in a header of its own.
  @idempotent(required: true, header: "X-Request-Id")
  post "/" create(body: Rename) -> 201 Shelf
}

example "a tag that is not the current version is refused" {
  given shelf = { revision: 4 }
  ifMatch 3
  rename(id: shelf.id, body: { name: "Blue" }) -> PreconditionFailed { expected: 3, actual: 4 }
}

example "a key that was used replays its answer and loads nothing" {
  given shelf = absent
  key "k-1" stored ok
  rename(id: "00000000-0000-4000-8000-000000000001", body: { name: "Blue" }) -> ok
}

example "the same key with other parameters is a conflict" {
  given shelf = { revision: 4 }
  key "k-1" other
  rename(id: shelf.id, body: { name: "Green" }) -> Conflict
}
```

**`@version`** marks one required `int` or `long` field as the model's version. A success whose type is that model carries `ETag: "<version>"`. A request to an endpoint with a fact of such a model may send `If-Match`; the check runs after the policies and before the transition guard:

- `*`, or no header: the request passes, and the handler is given no version to write against.
- A tag that is the fact's current version: it passes, and the handler is given **the version that was checked**.
- Any other tag: **`412 PreconditionFailed`** with `expected` (what the caller sent) and `actual`, before your handler runs.
- A header that is not `*` or one strong tag with a number (`"3"`), a weak tag (`W/"3"`) or a list is `422 ValidationError` at `header.If-Match`.

**This is a guard, not a lock**, like a state transition. Two requests can pass the check together, so the handler writes conditionally (`UPDATE ... WHERE id = $id AND revision = $version`) and answers `PreconditionFailed` itself when the row moved on. The handler receives the checked version as `version`, next to the facts and the `transition`:

```ts
async rename({ id, body, version }) {
  // `version` is the tag that was checked ('4' for a long), or undefined: write only if the row still has it
  return shelves.renameIf(id, body.name, version);
},
```

**`@idempotent`** makes a retry safe. A request that carries the key (`Idempotency-Key` unless you name another header) is looked up in a **store** after validation. A stored answer for the same key and the same parameters is sent again, with `Veld-Idempotent-Replay: true`, and no fact is loaded and the handler is not called. A key that is still running, or used with other parameters, is `409 Conflict`. Success answers and declared errors are stored; a `5xx` is not, so a retry runs again. With `required: true` a request without the key is `422`. The key is scoped to the operation and, when the endpoint has auth, to the caller: one caller's key never replays another caller's answer.

**What a caller sends.** A generated client takes two more arguments after the declared ones, and sends only what it is given: it never invents a key and does not check the syntax of either.

| | TypeScript | Java | Rust |
|---|---|---|---|
| The tag | `ifMatch: shelf.revision` or `'*'` | `IfMatch.of(4)` or `IfMatch.any()` | `if_match: Some(IfMatch::Version(4))` or `IfMatch::Any` |
| The key | `idempotencyKey: 'k-1'` | `String idempotencyKey` (`null` sends none) | `idempotency_key: Some("k-1".into())` |

**What a handler gets.** `version` (`string` for a `long`, `number` for an `int` in TypeScript; `Long` or `Integer` in Java; `Option<i64>` or `Option<i32>` in Rust), after the facts and before the `transition`.

**The store.** You implement `IdempotencyStore` over your database, with three operations: `begin(scope, key, fingerprint)` (atomic: of two concurrent calls for a new key exactly one gets `started`; the others get `replay`, `running` or `other`), `complete(scope, key, answer)` and `release(scope, key)`. The fingerprint is a hash of the request in a canonical form, so two spellings of one request are one request. `MemoryIdempotencyStore` is generated for tests and **keeps everything for as long as it lives**: it is not a production store. How long an entry is kept is your store's business.

A server with an `@idempotent` endpoint does not start without a store, and without the **caller hook** (a function from the principal to a text) when the endpoint has auth:

```ts
createShelvesHandler(impl, {
  idempotency: {
    store: new veld.MemoryIdempotencyStore(),    // tests only: implement veld.IdempotencyStore over a table
    caller: (principal) => userId(principal),    // only when the endpoint has auth: who the key belongs to
  },
});
```

In Java the store and the caller are constructor parameters of `<Service>Hooks`; in Rust they are two required members of the hooks trait (`idempotency_store`, `idempotency_caller`), so a server without them does not compile. If the store fails at `begin`, the answer is `500` and the handler is not called, because running without the store could run a request twice. If it fails after the handler, the answer is still sent and the failure goes to `onError`.

**The `412` and the `409` are in the contract.** An endpoint declares `PreconditionFailed` and `Conflict` implicitly. `veld diff` calls adding `@version` or `@idempotent` compatible (unless `required: true`) and removing either one breaking.

## Derived fields

A field whose `=` is followed by an expression is **derived**: the server computes it from the other fields of the same value. A literal after `=` is still a default.

```veld
model Line {
  price: decimal
  qty: int
  total: decimal = price * qty
}

model Order {
  items: Line[] @length(max: 100)
  discount: decimal = 0
  subtotal: decimal = sum(items, i => i.total)
  total: decimal = subtotal - discount

  rule notNegative: total >= 0
    message "The discount is larger than the order"
}

@auth(none)
service Shop at "/shop" {
  /// The caller sends items and a discount; the server computes the totals.
  post "/orders" placeOrder(body: Order) -> 201 Order
}

example "the server computes the totals" {
  placeOrder(body: { items: [{ price: 10.00, qty: 3 }], discount: 5.00 })
    returns { items: [{ price: 10.00, qty: 3 }], discount: 5.00 }
    -> ok { total: 25.00 }
}

example "a discount larger than the order is refused" {
  placeOrder(body: { items: [{ price: 10.00, qty: 1 }], discount: 50.00 }) -> ValidationError
}
```

- **Nobody supplies a derived value.** A request may carry one, and the server drops it and computes its own, after the defaults and before the invariants, so a rule can read `total`. A value your handler returns is overwritten too: in the type a handler returns, a derived field is optional (`total?` in TypeScript, `null` in Java, any stand-in value in Rust) and whatever you put there is replaced. The handler receives the computed value.
- A derived field may read other derived fields; a cycle is `E0960`. A derived field must be required and may not be `@readonly` or have `@example` (`E0961`). Its type must fit the expression. In an example a derived field is never written, except in the pattern after `ok` or an error.
- A **client** keeps what the server sent and never recomputes it, because the server's contract may be newer. But every generated type has a function that computes the derived fields of a draft with the code the server runs, so a form can show `total` while the user types: `Order.derive(draft)` in TypeScript and `Order.derive(value)` in Java, and `order.derive()` in Rust, which fills the fields of a value you own in place and returns the violations of the fields that failed.
- If the expression fails (a division by zero, an overflow), the field is left out and one violation says `field total could not be computed`: `422` for a request, the output mode for a response. A rule that reads a field with no value is skipped, except an `allow`, which **fails closed**: a policy argument that cannot be evaluated is a denial.
- The constraints of a derived field (`@min`, `@length`) are not checked, because nobody supplies the value. Write a rule to constrain it.
- `veld diff` calls a changed expression possibly breaking, and a field that becomes derived possibly breaking where callers send the type, because what they send is now ignored without an error.

## Personal data: `@pii` and `@secret`

```veld
model Guest {
  id: uuid @readonly
  name: string @pii
  phone?: string @pii
  password: string @secret
}

@auth(bearer)
service Guests at "/guests" {
  /// Returns a guest.
  get "/{id}" getGuest(id: uuid) -> Guest
}
```

`@pii` says a field holds personal data; `@secret` says its value must never be shown (a password, a token, a key). A field may have both. **They change nothing on the wire**: the type, the validation, the signature and the rules are what they would be without them, and a rule may read the field.

What they do is about everything else the generated code emits:

- **No message repeats a value.** The message of a validation issue, of a violation or of a generated log line is a fixed text with paths and names, never the value of a field. Each runtime has a test that feeds a marker value through every failing path and searches every message for it.
- **A capture and an audit event leave the value out** and list the paths they left out in `redacted` ([testing with examples](testing.md), [the platform features](platform.md)).
- **`veld check` lints.** For the contract above:

```text
warning[L0016]: `@secret` field `Guest.password` can be sent: an answer of `Guests.getGuest`; return a separate model without it
```

`L0015` (`pii-without-auth`) warns about a `@pii` field that an `@auth(none)` endpoint can return. `L0016` (`secret-in-output`) warns about a `@secret` field that any answer, error, stream item or event can contain; its usual fix is a separate model for what the server returns. `L0017` (`pii-without-retention`) asks a model with personal data to say how long it is kept ([platform features](platform.md)).

**What they are not.** They stop generated code from repeating a value where nobody asked for it. They do not encrypt anything, they do not reach your own logs or your database, and they are not, by themselves, compliance with any regulation.

## Changing a rule

A rule whose expression you change can make requests fail that used to pass, or the other way round. Veld cannot tell which. `veld generate` therefore stops on a changed rule like on a breaking change: it lists it under "possibly breaking changes", asks on a terminal, fails off a terminal or with `--strict`, and goes on with `--accept-breaking`. `veld diff --strict` treats it the same way. Adding an event, a channel, a publisher or a subscriber does not stop anything.

## Asking a solver: `veld check --prove`

Rules can contradict each other, and an example cannot show it: an example needs a value, and a contradiction has none. `veld check --prove` hands the rules to an SMT solver (Z3 or cvc5; Veld links none) and asks three questions:

- Can the invariants of a model all hold together with its `@min`, `@max` and `@length`? If not, `E0970` names the rules of the unsatisfiable core.
- Can a `require` pass, given the invariants of the parameters and the `require` lines before it?
- Does a policy permit anybody?

```text
error[E0970]: no value of `Booking` can exist: its rules and constraints contradict each other
 --> demo/hello.veld:1:7
  = note: unsatisfiable core: rule `endAfterStart` (demo/hello.veld:5), rule `endBeforeStart` (demo/hello.veld:6)
```

`veld diff --prove` asks, for each rule that changed, whether the old rule accepted a value the new one rejects. A value the solver finds is shown only after the reference evaluator has confirmed it; otherwise the answer is *unknown*. Every question ends as *proved*, *counterexample*, *unknown* or *unsupported*; *unknown* and *unsupported* are listed (`W0970`) and never turned into a pass or a failure.

The solver is `--solver <path>`, then `VELD_SOLVER`, then `z3` and `cvc5` on `PATH`; `--prove-timeout <seconds>` limits each question (5 by default). Without a solver, `--prove` says so in one line and the check goes on. Floats, the content of strings, `matches`, comprehensions, `sum` and `now` are left open, so a proved contradiction holds however much was left open, while a value found for an open question may not be real and is confirmed first. The answers are about the rules of the contract, not about handlers, data or deployed code. The exact fragment is in [`spec/rules.md`](../../spec/rules.md) section 18.

## The rule book: `veld export rules`

```bash
veld export rules                 # to the terminal
veld export rules -o RULES.md     # to a file you own
```

The rules of a contract are also the rules of the business, and the people who know them do not read `.veld` files. `veld export rules` writes them as Markdown: for each service package, the models, errors and events that have invariants (each rule by its message, or its name, with its doc comment and its expression), the state machines as tables of moves, the policies, the endpoints that have rules (what they load, who may call them, which move they make, what they require and what they promise) and the examples with their outcomes. Rules that are audited or deprecated are marked. The output is the same for the same contract, so it can be committed and reviewed like code. The file is yours: `generate` and `clean` never touch it, and `veld export rules -o` refuses to overwrite a different file without `--force`. `--service NAME` limits it to one service.

## What belongs in the contract

Put a rule in the contract when it is about the data or the call and can be said with the fields you have: ranges, relations between fields, "this must exist and be open", a limit that depends on a loaded record, a promise about the result.

Keep it in code when it needs something a rule cannot do: a database query beyond loading one record by key, a call to another service, a random or time-dependent decision beyond `now`, a state that changes between requests (a nightly rate that depends on bookings made earlier). A rule never has side effects.

## When the client and the server disagree

Your server may change its rules after a client was built. The server sends the digest of its rules in a `Veld-Rules` header. When it differs from the one the client was generated with, the client stops its local checks (the server still checks) and calls `onContractMismatch` once:

```ts
new BookingsClient({
  baseUrl,
  onContractMismatch: ({ service }) => console.warn(`The ${service} rules changed. Rebuild the app.`),
});
```

A browser can read this header from another origin only if the server sends `Access-Control-Expose-Headers: Veld-Rules`. Without it the client still works, but it never rejects a request locally.

## What is not done

The sections on `@version`, `@idempotent`, derived fields and `@pii` describe generated code and tests that are written and compile; they have **not been run yet**, and the whole suite is run once at the end. Specifically:

- **`@version`, `@idempotent` and derived fields** are generated by the Node, Java and Rust generators, and their vectors are still stored under a `.pending` name. The fingerprint of an idempotent request, where a value has several spellings, is held to 115 shared goldens that have never been compared across the three generators.
- **Generators.** Everything in this guide is enforced by the TypeScript client and the Node server, by Java (client, JDK server and Spring) and by Rust (client and axum server). A generator that cannot enforce a rule, a plugin for example, stops with error `E0801`. It never generates code that ignores a rule.
- **Events** are in [their own guide](events.md).
- Mutation of the database stays yours: a handler writes conditionally for `@version` and for a transition, and nothing here is a transaction.

## Where to go next

- [`examples/bookings`](../../examples/bookings): the project from this guide, with its README.
- [Testing with examples](testing.md).
- [Events](events.md), [the platform features](platform.md) and [the typed runtime config](runtime-config.md).
- [`spec/rules.md`](../../spec/rules.md): the language of rules and the wire format.
- [`spec/targets/typescript.md`](../../spec/targets/typescript.md): the generated check functions, the client and server steps.
- [`spec/targets/java.md`](../../spec/targets/java.md) and [`spec/targets/rust.md`](../../spec/targets/rust.md): the same for Java and Rust.
