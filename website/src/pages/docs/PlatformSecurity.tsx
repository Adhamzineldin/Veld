import { CodeBlock, Section, Sub, P, Info, Warn, List, Table } from './shared';

export default function PlatformSecurity() {
  return (
    <Section id="platform-security" title="Platform: security and data">
      <P>
        Five annotations that say who may see what, whose data it is, what was done with it and how often it may be
        asked for. Each is optional, has its own capability, and changes no byte of a contract that does not use it.
        All five need to know the caller, so each needs the <a href="#rules-policies">principal</a>, the value your auth
        hook returned. The three server targets (<code>node</code>, <code>java</code>, <code>rust</code>) generate them. The
        reference is <code>spec/platform.md</code> sections 1 to 9 and <code>spec/rules.md</code> section 19.3.
      </P>
      <Info>
        <strong>Status.</strong> This page describes the specification and what the generators emit. It does not say the
        feature is tested or ready for production: the test suites of these features had not been run when it was written.
      </Info>
      <CodeBlock title="guests.veld" lang="veld">{`model User {
  id: uuid
  tenantId: uuid @tenant
  roles: string[]
}

principal User

model Guest {
  id: uuid @readonly
  tenantId: uuid @tenant
  name: string @pii
  phone?: string @pii @visible(when: user.id == id || "support" in user.roles)
}

model Login {
  email: string @pii
  password: string @secret
}

@auth(bearer)
@audited
service Guests at "/guests" {
  /// At most ten reads a minute for each caller.
  @limit(10, per: minute, by: user)
  get "/{id}" getGuest(id: uuid) -> Guest {
    fact guest: Guest = id
  }

  post "/login" login(body: Login) -> 204
}

example "another caller does not see the phone" {
  given guest = { tenantId: "00000000-0000-4000-8000-0000000000aa" }
  as { id: "00000000-0000-4000-8000-0000000000bb", tenantId: "00000000-0000-4000-8000-0000000000aa", roles: [] }
  getGuest(id: guest.id) returns { tenantId: "00000000-0000-4000-8000-0000000000aa", phone: "+201000000001" }
    -> ok { phone: absent }
}

example "a guest of another tenant is not found, not forbidden" {
  given guest = { tenantId: "00000000-0000-4000-8000-0000000000bb" }
  as { id: "00000000-0000-4000-8000-0000000000bb", tenantId: "00000000-0000-4000-8000-0000000000aa", roles: [] }
  getGuest(id: guest.id) -> NotFound { resource: "guest" }
}`}</CodeBlock>

      <Sub id="platform-visibility">Field visibility: @visible</Sub>
      <List>
        <li>
          <code>@visible(when: e)</code> stands on an <strong>optional</strong> field of a model or an error (
          <code>E1101</code> otherwise): a client already handles its absence, so hiding it breaks no caller. The
          expression has the scope of an invariant plus the caller under the name of the principal (<code>user</code>
          ) and <code>now</code>.
        </li>
        <li>
          The server drops the field from every value it sends to a caller, at any depth (a nested model, a list,
          a page, a union arm), after the output rules, so an <code>ensure</code> sees the whole value.
        </li>
        <li>
          <strong>It fails closed.</strong> The field is dropped when the expression is false, when it cannot be
          evaluated, and when the request has no caller of that principal type. <code>veld check</code> warns about an
          endpoint with no such caller (<code>W1101</code>), because the field can never be seen there.
        </li>
        <li>
          It does not apply to what a caller sends. An event must not reach a field with <code>@visible</code> (
          <code>E1101</code>): a published event has no caller to decide for.
        </li>
      </List>

      <Sub id="platform-tenancy">Tenancy: @tenant</Sub>
      <List>
        <li>
          <code>@tenant</code> on a field of type <code>uuid</code>, <code>string</code>, <code>int</code> or <code>long</code>{' '}
          makes the model <strong>tenant-scoped</strong>. The caller&apos;s tenant is the value of the <code>@tenant</code>{' '}
          field of the principal, so such a service needs a principal with one and auth on every such endpoint (
          <code>E1110</code>).
        </li>
        <li>
          A tenant field is set by the server, never by the caller: a request does not carry it, as with{' '}
          <code>@readonly</code>.
        </li>
        <li>
          A fact of another tenant is <strong>not found</strong> (<code>404</code>), never <code>403</code>, so a caller cannot learn
          that another tenant&apos;s record exists. Your loader should query by tenant; the check is for the loader that
          does not.
        </li>
        <li>
          Before a value is sent, every tenant-scoped value in it is compared with the caller&apos;s tenant. A value of
          another tenant is never sent: the answer is <code>500 Internal</code> with no detail and the violation hook
          hears it. A caller with no tenant sees no tenant-scoped data: there is no &quot;all tenants&quot; caller.
        </li>
        <li>
          An event with a tenant field carries its text in the CloudEvents attribute <code>veldtenant</code>; a
          consumer reads it and does not check it, because it has no caller.
        </li>
      </List>

      <Sub id="platform-audit">The audit log: @audited</Sub>
      <P>
        <code>@audited</code> on an endpoint, or on a service for all its endpoints, makes the server call your{' '}
        <code>audit(event)</code> hook once for every request that matched the endpoint, whatever the outcome, after the
        outcome is known and before the answer is written. A refused call is recorded too.
      </P>
      <CodeBlock title="TypeScript" lang="ts">{`createGuestsHandler(impl, {
  facts,
  auth,
  caller: (principal) => (principal as User).id,
  audit: async (event) => {
    // event.operation, event.time, event.principal, event.outcome ({ status, error? }),
    // event.parameters, event.facts, event.result, event.hidden, event.redacted
    await auditLog.write(JSON.stringify(event));
  },
});`}</CodeBlock>
      <List>
        <li>
          <code>hidden</code> lists the wire paths that <code>@visible</code> dropped from the result, and{' '}
          <code>redacted</code> the paths left out because of <code>@pii</code> or <code>@secret</code>: those values are
          never in the event.
        </li>
        <li>
          When the hook fails, the answer is sent unchanged and the failure goes to <code>onError</code>. The handler has
          already done its work, and a <code>500</code> would make the caller repeat it.
        </li>
        <li>
          An application that needs the audit record and the state change in <strong>one transaction</strong> writes the
          record in its handler. This hook cannot give that. <code>@audited</code> on a <code>ws</code> endpoint is{' '}
          <code>E0801</code>.
        </li>
      </List>

      <Sub id="platform-limits">Rate limits: @limit</Sub>
      <List>
        <li>
          <code>@limit(n, per: second | minute | hour | day, by: user | tenant | ip)</code> on an endpoint, or on a
          service as the default of its endpoints; each endpoint is counted on its own.
        </li>
        <li>
          <code>user</code> needs auth and the <code>caller</code> hook (the same text the idempotency scope uses),{' '}
          <code>tenant</code> needs a principal with a tenant field, and <code>ip</code> needs a hook that returns the
          client address, because only your application knows which proxy header to trust. A server that needs one
          and has none does not start.
        </li>
        <li>
          The hooks take a <code>limiter</code> with one operation, <code>take(key, limit, windowSeconds)</code>, that answers{' '}
          <code>allowed</code> and <code>retryAfterSeconds</code>. A memory limiter is generated, and used when you give none,
          with a note at start-up that it counts per process.
        </li>
        <li>
          A refused call answers the prelude&apos;s <code>429 TooManyRequests</code> with <code>retryAfter</code> and the{' '}
          <code>Retry-After</code> header, after authentication and before the middleware, so it costs nothing more. When
          the limiter itself fails, the call is <strong>allowed</strong> and the failure goes to <code>onError</code>.
        </li>
        <li>
          A generated client that gets <code>429</code> with <code>retryAfter</code> waits that long and sends the request
          again, once, when the endpoint is a <code>get</code> or is <code>@idempotent</code>. The client option{' '}
          <code>retryOnLimit: false</code> turns the wait off.
        </li>
      </List>

      <Sub id="platform-pii">@pii and @secret</Sub>
      <P>
        Both mark a field of a model, an error or an event and take no argument. <code>@pii</code> says the field holds
        personal data; <code>@secret</code> says its value must never be shown. <strong>They change nothing on the wire</strong>:
        the type, the validation, the signature and the rules are what they would be without them.
      </P>
      <List>
        <li>
          Generated code leaves the value of every such field out of what it emits besides the answer: the{' '}
          <a href="#platform-audit">audit event</a>, a captured violation (<code>veld test --from-violation</code>), and the
          messages of validation issues and violations, which are fixed texts with paths and names, never a value.
        </li>
        <li>
          Two lints warn by default: <code>L0015</code> a <code>@pii</code> field that an endpoint with no auth can return,
          and <code>L0016</code> a <code>@secret</code> field that any response, error, stream item or event can contain. The usual
          fix is a separate model for what the server returns.
        </li>
        <li>
          <code>veld diff</code> lists adding or removing either as non-breaking, so a reviewer sees it.{' '}
          <code>veld export retention</code> lists the models that hold them (<a href="#platform-messages">messages and
          retention</a>).
        </li>
      </List>
      <Warn>
        These annotations stop generated code from repeating a value where nobody asked for it. They do not encrypt
        anything, they do not reach your own logs or database, and they are not by themselves compliance with any
        regulation.
      </Warn>

      <Table
        head={['Diagnostic', 'Meaning']}
        rows={[
          [<code>E1101</code>, '@visible on a field that is not optional, in a package without a principal, or reached by an event'],
          [<code>W1101</code>, 'An endpoint returns a @visible field and has no caller of that principal type'],
          [<code>E1110</code>, '@tenant is wrong: two in one model, an optional or unsuitable field, a principal without one, or an endpoint without auth'],
          [<code>E1120</code>, '@limit is wrong: two on one endpoint, a bad count, window or subject, or a subject the endpoint cannot supply'],
        ]}
      />
      <Info>
        None of the four can be turned off by a setting: <code>audit</code> and <code>off</code> of the output mode do not
        apply to visibility, the tenant check or a limit. The order in the pipeline is: match, auth, the limit,
        middleware, validation, invariants, facts (each compared with the caller&apos;s tenant), policies, the handler, the
        output rules, the tenant check of the result, visibility, the audit event, the answer.
      </Info>
    </Section>
  );
}
