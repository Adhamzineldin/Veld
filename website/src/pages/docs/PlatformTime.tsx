import { CodeBlock, Section, Sub, P, Warn, List } from './shared';

export default function PlatformTime() {
  return (
    <Section id="platform-time" title="Platform: time and service levels">
      <P>
        Four annotations that bring time into the contract: a move that becomes due, a statement that exists only
        while a flag is on, a deadline for a request, and an objective for how fast and how reliably it answers.
        Each is optional and opt-in, and changes no byte of a contract that does not use it. The three server targets (
        <code>node</code>, <code>java</code>, <code>rust</code>) generate them. The reference is{' '}
        <code>spec/platform.md</code> sections 10 to 16.
      </P>
      <CodeBlock title="bookings.veld" lang="veld">{`enum BookingStatus {
  pending, paid, cancelled
  flow pending -> paid
  flow pending -> cancelled after hours(24)     // an unpaid booking expires
  final paid, cancelled
}

model Booking {
  id: uuid @readonly
  status: BookingStatus = .pending
  pendingSince: datetime
  start: datetime
  end: datetime
  rule maxStay: end - start <= days(14) when flag("shortStays")
}

@timeout(seconds(2))
@slo(p99: ms(300), errors: 0.1)
service Bookings at "/bookings" {
  /// Cancels a booking that has not been paid for a day. Run by a timer, callable by a person.
  post "/{id}/expire" expireBooking(id: uuid) -> 200 Booking {
    fact booking: Booking = id
    transition booking.status: pending -> cancelled since booking.pendingSince
  }

  post "/{id}/pay" payBooking(id: uuid) -> 200 Booking {
    fact booking: Booking = id
    transition booking.status: pending -> paid
  }
}

example "a booking that waited a day is due" {
  given booking = { status: .pending, pendingSince: "2026-06-10T12:00:00Z" }
  at "2026-06-11T12:00:00Z"
  expireBooking(id: booking.id) -> ok
}

example "a booking that waited a millisecond less is not due" {
  given booking = { status: .pending, pendingSince: "2026-06-10T12:00:00.001Z" }
  at "2026-06-11T12:00:00Z"
  expireBooking(id: booking.id) -> InvalidTransition { field: "status", from: "pending", to: "cancelled" }
}`}</CodeBlock>

      <Sub id="platform-timed">Timed moves: flow ... after</Sub>
      <List>
        <li>
          <code>flow pending -&gt; cancelled after hours(24)</code> says the move is legal only once the fact has been in{' '}
          <code>pending</code> for that long. An endpoint that takes the edge names the moment the clock started with{' '}
          <code>since booking.pendingSince</code>; before the duration has passed, the answer is{' '}
          <code>409 InvalidTransition</code>, like any illegal move. <code>veld check</code> warns about a timed edge no
          endpoint takes with <code>since</code> (<code>W0933</code>).
        </li>
        <li>
          <strong>The contract keeps no timer.</strong> The row that holds the state is the only source of truth, so
          the generated server asks <em>you</em> which moves are due and runs each through the ordinary pipeline. The
          server module has a loader interface with one method per timed endpoint
          (<code>BookingsDueLoaders.expireBooking(before, limit, ctx)</code> answers the parameters of up to{' '}
          <code>limit</code> calls whose fact entered the source state at or before <code>before</code>), and a function{' '}
          <code>runBookingsDueMoves(impl, hooks, options)</code> that answers a report of how many calls ran, moved, were
          refused with <code>InvalidTransition</code> (another request was first, which is expected) and failed.
        </li>
        <li>
          You decide when it runs: an interval, a cron job, a queue worker. The caller of those requests is{' '}
          <code>hooks.timer.principal()</code>, the principal you give your own timer, and the policies judge it like any
          caller.
        </li>
        <li>
          Running it twice, or on two machines at once, is safe exactly as far as your handler&apos;s{' '}
          <strong>conditional write</strong> is. The guard is not an atomic guarantee, here as for every transition.
        </li>
        <li>
          Every target, clients included, gets <code>timedMoves()</code> on the state machine, next to{' '}
          <code>nextStates</code>: the source, the target and the milliseconds of each, so an app can show &quot;expires in 3
          hours&quot;. In an example, <code>at &quot;...&quot;</code> sets the clock and a fact says when it entered the state.
        </li>
      </List>

      <Sub id="platform-flags">Flags: when flag(&quot;name&quot;)</Sub>
      <CodeBlock title="policies and a flow behind flags" lang="veld">{`model User {
  id: uuid
  roles: string[]
}

principal User

enum Phase {
  draft, live, archived
  flow draft -> live
  flow live -> archived when flag("archiving")
  final archived
}

model Room {
  id: uuid
  open: bool
  capacity: int
  phase: Phase = .draft
}

policy Manage(user: User, room: Room) {
  permit when "staff" in user.roles
  permit when "beta" in user.roles when flag("betaDesk")
  forbid when "suspended" in user.roles message "suspended" when flag("lockSuspended")
}

@auth(bearer)
service Rooms at "/rooms" {
  post "/{id}/book" bookRoom(id: uuid) -> Room {
    fact room: Room = id
    allow Manage(user, room)
    require room.capacity > 0
    require room.open when flag("openOnly")
  }
}

example "a flag that is on turns the statement on" {
  given flag "openOnly"
  given room = { open: false, capacity: 3 }
  as { id: "00000000-0000-4000-8000-0000000000aa", roles: ["staff"] }
  bookRoom(id: room.id) -> ValidationError
}`}</CodeBlock>
      <List>
        <li>
          <code>when flag(&quot;f&quot;)</code> is a suffix of one statement: an invariant, a <code>require</code>, an{' '}
          <code>ensure</code>, a <code>permit</code> or <code>forbid</code> clause, or a <code>flow</code> with one edge. It says the
          statement exists only while the flag is on. It is not an expression: <code>flag</code> cannot be called inside
          one. A name is 1 to 64 characters of letters, digits, <code>_ . -</code>, starting with a letter (<code>E0937</code>
          ). A flag no statement uses is <code>E0938</code> in an example.
        </li>
        <li>
          The hooks of a server whose contract uses flags require <code>flags</code>, a provider with one operation:{' '}
          <code>isOn(name, context)</code>, where the context has the principal, the caller&apos;s tenant text and the
          operation signature. <code>MemoryFlagProvider</code> is generated for tests. Each flag is asked at most once per
          request, so a request sees one answer.
        </li>
        <li>
          <strong>Off means the statement is not there:</strong> not evaluated, not reported, and for a flow, not an
          edge. <strong>When the provider fails</strong>, the statement that restricts applies and the one that grants
          does not: an invariant, a <code>require</code>, an <code>ensure</code> and a <code>forbid</code> count as on; a{' '}
          <code>permit</code> and a flow count as off. The failure goes to <code>onError</code>.
        </li>
        <li>
          A client has no provider. It skips flagged invariants in its local check, and its{' '}
          <code>can&lt;Endpoint&gt;</code> helpers take an optional last argument, a function from a flag name to a
          boolean; without it they decide as a failing provider does. <code>veld check</code> ends its summary with the
          flags the workspace uses and how many statements each gates.
        </li>
        <li>
          <code>veld diff</code> reads a flag as a staged rollout: a new flagged statement that restricts is possibly
          breaking, &quot;breaking once the flag is on&quot;. <code>--prove</code> asks its questions with every flag on.
        </li>
      </List>

      <Sub id="platform-timeout">Deadlines: @timeout</Sub>
      <List>
        <li>
          <code>@timeout(d)</code> on an endpoint, or on a service as the default of its endpoints. <code>d</code> is a positive
          constant duration of at most one hour. On an <code>sse</code> or <code>ws</code> endpoint it is <code>E0602</code>.
        </li>
        <li>
          Such an endpoint declares <code>DeadlineExceeded</code> (<code>504</code>, with <code>timeoutMs</code>) without you
          listing it. The request context carries the <code>deadline</code> and the target&apos;s usual way to notice it (an{' '}
          <code>AbortSignal</code> in TypeScript, <code>ctx.deadline()</code> and <code>ctx.expired()</code> in Java, a cancellation in
          Rust). When the pipeline has no answer by then, the server answers <code>504</code>.
        </li>
        <li>
          A generated client method of such an endpoint uses <code>d</code> as its default timeout when the caller sets
          none.
        </li>
        <li>
          An answer to a request that hit its deadline is not stored for an idempotency key: a <code>5xx</code> removes the
          entry.
        </li>
      </List>
      <Warn>
        <strong>Where the language cannot stop a running handler, the handler runs on and its answer is dropped.</strong> A
        handler that writes must watch the deadline itself, or the write can happen after the caller was told{' '}
        <code>504</code>.
      </Warn>

      <Sub id="platform-slo">Service levels: @slo</Sub>
      <List>
        <li>
          <code>@slo(p50: ..., p90: ..., p95: ..., p99: ..., errors: 0.1)</code> on an endpoint, or on a service. At least one
          argument. A percentile is a positive duration (that share of requests answers within it); <code>errors</code> is
          a decimal above 0 and below 100, the most percent of requests that may end in a <code>5xx</code>.
        </li>
        <li>
          <strong>The contract only states the objective.</strong> Generated code measures; it does not alert, shed load
          or refuse a request. The hooks take an optional <code>metrics(m)</code>, called once for every request that
          matched an endpoint of that server, with the answer ready. The metric is <code>http.server.request.duration</code>{' '}
          in seconds, and its attributes are those of the OpenTelemetry HTTP semantic conventions (plus{' '}
          <code>veld.service</code>, <code>veld.endpoint</code> and <code>veld.operation</code>), so an exporter needs no mapping and
          the generated code depends on none. A failing hook is ignored.
        </li>
        <li>
          <code>veld export slo [-o FILE]</code> writes one YAML file of OpenSLO v1 documents, one per stated objective,
          with Prometheus queries over that metric. A latency threshold that is not a bucket boundary of your
          histogram is yours to fix: the file is yours, as the OpenAPI file is. A workspace without <code>@slo</code> is{' '}
          <code>E0803</code>.
        </li>
      </List>
      <CodeBlock title="Shell" lang="bash">{`veld export slo -o slo.yaml`}</CodeBlock>
    </Section>
  );
}
