import { CodeBlock, Section, Sub, P, Info, Warn, List, Table } from './shared';

export default function VersionIdempotency() {
  return (
    <>
      <Section id="rules-version" title="Versions: @version and If-Match">
        <P>
          Two clients read the same shelf, both rename it, and the second write silently wins. Mark one field
          as the version of the model and the server compares it for you. The reference is{' '}
          <code>spec/rules.md</code> sections 11.7 to 11.12.
        </P>
        <Info>
          <strong>Status.</strong> This page describes the specification and what the generators emit. It does not say the
          feature is tested or ready for production: the test suites of these features had not been run when it was written.
        </Info>
        <CodeBlock title="shelves.veld" lang="veld">{`model Shelf {
  id: uuid @readonly
  name: string
  @version
  revision: long
}

model Rename { name: string }

service Shelves at "/shelves" {
  /// Renames a shelf. A caller that read revision 4 sends If-Match: "4".
  put "/{id}" rename(id: uuid, body: Rename) -> Shelf {
    fact shelf: Shelf = id
  }
}

example "a stale tag is refused" {
  given shelf = { revision: 4 }
  ifMatch 3
  rename(id: shelf.id, body: { name: "Blue" }) -> PreconditionFailed { expected: 3, actual: 4 }
}

example "a star passes whatever the version is" {
  given shelf = { revision: 4 }
  ifMatch any
  rename(id: shelf.id, body: { name: "Blue" }) -> ok
}`}</CodeBlock>
        <List>
          <li>
            <code>@version</code> marks one required <code>int</code> or <code>long</code> field of a model. A
            second one, an optional one or another type is <code>E0602</code>.
          </li>
          <li>
            A response whose type is such a model carries <code>ETag: &quot;4&quot;</code>, the version of the returned
            value.
          </li>
          <li>
            An endpoint with a fact of that model checks <code>If-Match</code> in step 6, after the policies and
            before the transition guard. <code>*</code> passes. A tag that is not the fact&apos;s version answers{' '}
            <code>412 PreconditionFailed</code> with <code>expected</code> and <code>actual</code>, and the endpoint
            declares that error without you listing it. A request without <code>If-Match</code> is not checked.
          </li>
          <li>
            A malformed tag (a weak one, a list, <code>&quot;03&quot;</code>) is a <code>422 ValidationError</code> with one issue at{' '}
            <code>header.If-Match</code>.
          </li>
          <li>
            A parameter or a fact called <code>version</code> on such an endpoint is <code>E0920</code>, and a
            parameter bound to <code>If-Match</code> is <code>E0602</code>: the server reads the header itself.
          </li>
        </List>
        <Warn>
          <strong>This is a guard, not a lock</strong>, as for a <a href="#rules-states">transition</a>. A second
          request can change the row after the check. The handler receives the version that was checked and must
          write conditionally (<code>UPDATE ... WHERE id = $id AND revision = $version</code>), answering{' '}
          <code>PreconditionFailed</code> itself when the row has moved on.
        </Warn>

        <Sub id="rules-version-handler">In the handler, and in the client</Sub>
        <P>
          The handler gets <code>version</code> next to the facts and the transition. It is absent without{' '}
          <code>If-Match</code>, with <code>*</code>, and when the guarded fact is absent. Its type is the one of the
          field in the target&apos;s developer-facing form (<code>string</code> for a <code>long</code>, <code>number</code> for
          an <code>int</code> in TypeScript).
        </P>
        <CodeBlock title="TypeScript (a handler with the shape the generator gives it)" lang="ts">{`async rename({ body, shelf, version }) {
  // The version the server checked, or the one the fact has when the caller sent none.
  const expected = version ?? shelf.revision;
  const saved = await db.renameShelf(shelf.id, body.name, expected); // UPDATE ... WHERE revision = $3
  if (saved === null) throw new PreconditionFailed({ expected, actual: await db.revisionOf(shelf.id) });
  return saved;
},`}</CodeBlock>
        <P>
          A generated client method of such an endpoint takes an optional <code>ifMatch</code> after the declared
          parameters: a version typed like the field, or the constant for <code>*</code> (<code>&apos;*&apos;</code> in
          TypeScript, <code>IfMatch.any()</code> in Java, <code>IfMatch::Any</code> in Rust). The client writes the header
          and checks the syntax of nothing: a malformed value comes back as a typed <code>ValidationError</code>.
        </P>
        <CodeBlock title="TypeScript client" lang="ts">{`const shelf = await shelves.rename({ id, body: { name: 'Blue' }, ifMatch: '4' });
await shelves.rename({ id, body: { name: 'Red' }, ifMatch: '*' });`}</CodeBlock>
        <Info>
          A parameter called <code>ifMatch</code> on a guarded endpoint (or <code>idempotencyKey</code> on an{' '}
          <code>@idempotent</code> one) is <code>E0801</code> in a generator, so that one contract means the same
          thing in every target. All three server targets (<code>node</code>, <code>java</code>, <code>rust</code>) and the
          three clients generate both annotations.
        </Info>
        <P>
          <code>veld diff</code> judges the change by what it does to a caller built against the old contract:
          adding <code>@version</code> is compatible, removing it or moving it to another field is breaking, and a
          new <code>required: true</code> on an idempotent endpoint is breaking.
        </P>
      </Section>

      <Section id="rules-idempotency" title="Idempotency: @idempotent">
        <P>
          A client that lost its connection cannot know whether its <code>POST</code> ran. With{' '}
          <code>@idempotent</code> it sends the same key again and the server answers from what it stored, without
          running the request twice.
        </P>
        <CodeBlock title="bookings.veld" lang="veld">{`model Room {
  id: uuid
  capacity: int
}

model NewBooking {
  guests: int
  rule atLeastOne: guests >= 1
}

model Booking {
  id: uuid
  guests: int
}

error RoomFull 409 { capacity: int }

service Bookings at "/bookings" {
  /// The key is optional: a request without one is not idempotent.
  @idempotent
  post "/" book(body: NewBooking) -> 201 Booking | RoomFull {
    fact room: Room
    require body.guests <= room.capacity else RoomFull { capacity: room.capacity }
  }

  /// The key is required and travels in another header.
  @idempotent(required: true, header: "X-Request-Id")
  post "/paid" pay(body: NewBooking) -> 201 Booking
}

example "a key that was used replays its answer and loads nothing" {
  given room = absent
  key "k-1" stored RoomFull { capacity: 2 }
  book(body: { guests: 3 }) -> RoomFull { capacity: 2 }
}

example "the same key with other parameters is a conflict" {
  key "k-1" other
  book(body: { guests: 3 }) -> Conflict
}`}</CodeBlock>
        <List>
          <li>
            <code>@idempotent(header: &quot;Idempotency-Key&quot;, required: false)</code> is the default. A key is 1 to 255
            visible ASCII characters; another key is a <code>422</code> with an issue at the header, and so is a
            missing one when <code>required</code> is true. Neither is ever replayed.
          </li>
          <li>
            After the rules of step 5 the server asks a <strong>store</strong>: nothing known, and the request
            runs and its answer is stored; the same key with the same parameters, and the stored answer is sent
            again with <code>Veld-Idempotent-Replay: true</code>, no fact is loaded and your handler is not called.
          </li>
          <li>
            The same key with other parameters, or while the first request still runs, is{' '}
            <code>409 Conflict</code>; its <code>message</code> says which. <code>Conflict</code> is a prelude error
            that the endpoint declares without you listing it.
          </li>
          <li>
            A success and every error below 500 are stored, the ones of step 6 included (<code>404</code>,{' '}
            <code>403</code>, <code>412</code>). A <code>5xx</code> removes the entry, so the next try runs again. A
            replay does not check <code>If-Match</code> and evaluates no rule: it is the same answer, not a new one.
          </li>
          <li>
            The scope of a key is the operation and, when the endpoint has auth, the caller: one caller&apos;s key never
            replays another caller&apos;s answer. The fingerprint of a request is the first 16 hex characters of the
            SHA-256 of its bound parameters in canonical JSON (RFC 8785), so <code>007</code> and <code>7</code> in a
            path are one value.
          </li>
          <li>
            It is <code>E0602</code> on a stream or <code>ws</code> endpoint, on a header that is not a token and on{' '}
            <code>Authorization</code>, <code>Content-Type</code>, <code>If-Match</code> and the like.
          </li>
        </List>

        <Sub id="rules-idempotency-store">The store you implement</Sub>
        <P>
          The server needs an <code>IdempotencyStore</code>, with three operations: <code>begin(scope, key, fingerprint)</code>{' '}
          answers <code>started</code>, <code>replay</code> (with the stored answer), <code>running</code> or <code>other</code>;{' '}
          <code>complete(scope, key, answer)</code> keeps the answer; <code>release(scope, key)</code> removes the entry.{' '}
          <code>begin</code> must be atomic: of two concurrent calls for an unknown key, exactly one gets{' '}
          <code>started</code>. A <code>MemoryIdempotencyStore</code> is generated for tests; it keeps every entry for as
          long as it lives, so it is not a store for a deployment.
        </P>
        <CodeBlock title="TypeScript" lang="ts">{`const handler = createBookingsHandler(impl, {
  facts: loaders,
  idempotency: {
    store: new veld.MemoryIdempotencyStore(),          // yours implements veld.IdempotencyStore
    caller: (principal) => (principal as User).id,     // only for an endpoint with auth
  },
});`}</CodeBlock>
        <List>
          <li>
            The type requires <code>idempotency</code> where the language can; where it cannot, creating the
            handler fails and names the first endpoint that lacks it. No server finds this out at its first request.
          </li>
          <li>
            A <code>StoredAnswer</code> is the status, the bytes that were sent, and the content type, the{' '}
            <code>ETag</code>, the <code>Location</code> and, for a server whose service has{' '}
            <a href="#platform-messages">message catalogs</a>, the language of the answer, so a replay is sent in the
            language it was stored in.
          </li>
          <li>
            When <code>begin</code> fails the answer is <code>500 Internal</code> and the handler is not called:
            running without the store could run a request twice. When <code>complete</code> or <code>release</code>{' '}
            fails the answer is sent as it is and the failure goes to <code>onError</code>. An entry never stays
            &quot;running&quot; because the server gave up: a thrown error or a dropped request releases it.
          </li>
        </List>
        <P>
          A client method takes <code>idempotencyKey</code> (required when the annotation says so) and sends it in
          the header the annotation names. It never invents a key.
        </P>
        <CodeBlock title="TypeScript client" lang="ts">{`await bookings.book({ body: { guests: 2 }, idempotencyKey: crypto.randomUUID() });`}</CodeBlock>
        <Info>
          With <code>testing = true</code> the test handler takes the state of the store for a request from the header{' '}
          <code>Veld-Test-Idempotency</code>, which is how the <code>key ... stored</code> examples run against a live
          server (<a href="#rules-testing">Examples and veld test</a>).
        </Info>
        <Table
          head={['Change (veld diff)', 'Verdict']}
          rows={[
            [<code>@idempotent</code>, 'added: compatible, breaking with required: true'],
            [<code>@idempotent</code>, 'removed: breaking, a retry with the same key runs again'],
            [<code>required</code>, 'becomes true: breaking, a request without the key is a 422'],
          ]}
        />
      </Section>
    </>
  );
}
