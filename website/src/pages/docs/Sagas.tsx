import { CodeBlock, Section, Sub, P, Warn, List, Table } from './shared';

export default function Sagas() {
  return (
    <Section id="sagas" title="Sagas (experimental)">
      <Warn>
        <strong>Experimental.</strong> A server gets a saga only with the target option <code>sagas = &quot;experimental&quot;</code>.
        Without it a contract with a <code>saga</code> endpoint is <code>E0801</code> at the endpoint. The option stays until
        the crash tests of <code>spec/platform.md</code> section 21 (stop the orchestrator after every save, resume it,
        and find every effect once or undone once) exist for the target. This page describes what the text says; it
        does not say that this has been run, and it does not say a saga is ready for production.
      </Warn>
      <P>
        A saga is an endpoint whose implementation is generated: a list of calls to other endpoints, each with an
        optional call that undoes it. It is not a transaction: between a step and its compensation other requests see
        the step&apos;s effect.
      </P>
      <CodeBlock title="checkout.veld" lang="veld">{`model Order {
  roomId: string
  amount: int
}

model HoldRequest { roomId: string }
model ChargeRequest { amount: int }
model Hold { id: string, bookingId: string }
model Charge { id: string }
model Booking { id: string }

error RoomFull 409 { capacity: int }
error PaymentDeclined 402 { reason: string }

service Rooms at "/rooms" {
  @idempotent
  post "/hold" hold(body: HoldRequest) -> Hold | RoomFull

  @idempotent
  post "/release/{id}" release(id: string) -> 204
}

service Payments at "/payments" {
  @idempotent
  post "/charge" charge(body: ChargeRequest) -> Charge | PaymentDeclined

  @idempotent
  post "/refund/{id}" refund(id: string) -> 204
}

service Bookings at "/bookings" {
  @idempotent
  post "/confirm/{id}" confirm(id: string) -> Booking | NotFound
}

service Checkout at "/checkout" {
  saga post "/" checkout(body: Order) -> Booking | RoomFull | PaymentDeclined {
    step hold    = Rooms.hold(body: { roomId: body.roomId })           compensate Rooms.release(id: hold.id)
    step charge  = Payments.charge(body: { amount: body.amount })      compensate Payments.refund(id: charge.id)
    step confirm = Bookings.confirm(id: hold.bookingId)
    timeout minutes(5)
  }
}

example "a declined payment releases the room" {
  given step hold = { id: "h-1", bookingId: "b-1" }
  given step charge = PaymentDeclined { reason: "funds" }
  key "k-1"
  checkout(body: { roomId: "r-1", amount: 100 }) -> PaymentDeclined
  expect compensated hold
}`}</CodeBlock>
      <P>
        In a workspace the services are separate members and the saga&apos;s service lists the ones it calls in{' '}
        <code>consumes</code>; here they share one package to keep the page short.
      </P>
      <CodeBlock title="services/checkout/veld.toml" lang="toml">{`[service]
consumes = ["rooms", "payments", "bookings"]

[server]
emitter = "node"

[server.options]
sagas = "experimental"      # any other value is E0802`}</CodeBlock>

      <Sub id="sagas-contract">What the contract says</Sub>
      <List>
        <li>
          <code>saga</code>, <code>step</code>, <code>compensate</code> and <code>timeout</code> are contextual words. A{' '}
          <strong>step</strong> calls an endpoint of a service this service consumes, or of its own, with named
          arguments that are rule expressions over the saga&apos;s parameters and the results of earlier steps (each under
          its step&apos;s name). <code>compensate</code> names the call that undoes the step and may read its own step. The
          result is the value of the last step, whose type must be the saga&apos;s success type.
        </li>
        <li>
          <strong>Every call is retried, so every call must be safe to repeat:</strong> the endpoint of every step and of
          every <code>compensate</code> must be <code>@idempotent</code> (<code>E1202</code>). The orchestrator sends the key{' '}
          <code>&lt;saga id&gt;.&lt;step&gt;</code>, and <code>&lt;saga id&gt;.&lt;step&gt;.undo</code> for a compensation.
        </li>
        <li>
          A saga endpoint is itself <code>@idempotent(required: true)</code>, implicitly: the caller&apos;s key is the
          saga&apos;s id. A caller that lost its connection sends the same request again and gets the stored answer, or{' '}
          <code>409 Conflict</code> while the saga still runs. A client sees an ordinary <code>post</code> with a required
          key.
        </li>
        <li>
          <code>timeout d</code> is required: the time from the start within which the last step must have answered. The
          prelude gains <code>SagaFailed</code> (<code>502</code>, with <code>step</code> and <code>compensated</code>), which a saga
          declares implicitly.
        </li>
        <li>
          <code>veld check</code> reports a step that names a service not consumed, an endpoint that does not exist or
          arguments that do not fit (<code>E1201</code>), a saga that is not well formed (<code>E1203</code>), and a step that is not
          the last and has no <code>compensate</code> (<code>W1201</code>): once it has run, the saga cannot be undone past it.
        </li>
      </List>

      <Sub id="sagas-orchestrator">What the orchestrator does</Sub>
      <List>
        <li>
          <strong>It saves its state after every answer.</strong> A success saves the value and starts the next
          step. A <em>declared error</em> of the step&apos;s endpoint fails the step for good and is not retried. No answer
          or a <code>5xx</code> repeats the call after 200 ms, doubling up to 5 s, until it answers or the deadline passes.
        </li>
        <li>
          When a step fails, the state becomes <code>compensating</code> and the <code>compensate</code> calls of the steps that
          succeeded run in reverse order. A step whose call got no answer may have happened, so the orchestrator
          repeats it with the same key to learn what it did, and undoes it like any other.
        </li>
        <li>
          A compensation that answers a declared error, or runs out of time, ends the saga <strong>stuck</strong>: it
          needs a person. The hook <code>onSagaStuck(state)</code> is called and the state stays in the store.
        </li>
        <li>
          The answer: every step succeeded, the last value; compensated after a declared error that is one of the
          saga&apos;s own, that error; otherwise <code>502 SagaFailed</code> with the step and <code>compensated: true</code>; stuck,{' '}
          <code>502 SagaFailed</code> with <code>compensated: false</code>.
        </li>
        <li>
          The calls go through the generated clients of the services, with <strong>the credentials you configured in
          them</strong>. The caller&apos;s credentials are never forwarded, because a saga resumed after a crash has none. If
          the services scope their idempotency keys by caller, give the orchestrator&apos;s clients one stable identity.
        </li>
      </List>

      <Sub id="sagas-store">What you implement</Sub>
      <P>
        The service interface has no method for a saga endpoint. The hooks require <code>sagas</code>: a{' '}
        <code>SagaStore</code> over your own store (<code>MemorySagaStore</code> is generated for tests), the clients of the
        consumed services and, optionally, <code>onSagaStuck</code>. A saga does not use the idempotency store: the saga store
        is its record, and <code>create(state)</code> answers <code>created</code> or <code>exists</code> atomically.
      </P>
      <Table
        head={['SagaStore', 'Does']}
        rows={[
          [<code>create(state)</code>, <>makes the saga, or answers <code>exists</code></>],
          [<code>save(state)</code>, 'keeps the state after every answer'],
          [<code>load(id)</code>, 'the state, or none'],
          [<code>unfinished(limit)</code>, <>the sagas that are <code>running</code> or <code>compensating</code></>],
          [<code>claim(id, owner, untilMs)</code>, 'gives one orchestrator the saga for a time, so two processes that resume do not both run it'],
        ]}
      />
      <CodeBlock title="TypeScript" lang="ts">{`const hooks: CheckoutHooks = {
  facts,
  auth,
  sagas: {
    store: new MemorySagaStore(),          // yours implements SagaStore
    clients: createClients(runtime),       // the clients of rooms, payments and bookings
    onSagaStuck: (state) => pager.notify(state.id),
  },
};
const handler = createCheckoutHandler(impl, hooks);

// when the server starts, and on an interval: go on with what a crash left half done
await resumeCheckoutSagas(hooks);`}</CodeBlock>
      <P>
        Examples state what each call answers and what must have happened: <code>given step s = &lt;value | Error | unavailable&gt;</code>,{' '}
        <code>given undo s = ...</code>, <code>expect compensated a, b</code> and <code>expect stuck</code>. The reference evaluator
        runs the plan without a network. <code>veld diff</code> judges a change of the step list, a call, an argument, a
        compensation or the timeout as possibly breaking: callers see the same endpoint and the same types, but another
        behaviour. <code>veld test --fuzz</code> leaves saga endpoints alone.
      </P>
    </Section>
  );
}
