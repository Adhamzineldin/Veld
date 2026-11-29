import { CodeBlock, Section, Sub, P, Info, Warn, List, Table } from './shared';

export default function PlatformMessages() {
  return (
    <Section id="platform-messages" title="Messages in other languages, and retention">
      <P>
        Two features about the text and the lifetime of data. A service can answer in the language of the request,
        with texts you keep in files next to the contracts. A model can say how long its values are kept, and a
        job you run reads that from the generated code. The reference is <code>spec/platform.md</code> sections 22
        to 24. Both are opt-in, and a service without them generates the bytes it generated before.
      </P>
      <CodeBlock title="bookings.veld" lang="veld">{`model NewBooking {
  nights: int
  rule atMost30Days: nights <= 30 message "A stay is 30 nights at most"
}

@retain(days(30), since: checkedOutAt, then: anonymize)
model Guest {
  id: uuid @readonly
  name: string @pii
  phone?: string @pii
  checkedOutAt?: datetime
}

service Bookings at "/bookings" {
  post "/" createBooking(body: NewBooking) -> 201 NewBooking
  get "/guests/{id}" getGuest(id: uuid) -> Guest
}`}</CodeBlock>

      <Sub id="platform-catalogs">Message catalogs</Sub>
      <P>
        A service member may have a directory <code>messages</code> next to its contracts (<code>[service] messages = &quot;...&quot;</code>{' '}
        names another), with one file per language: <code>&lt;tag&gt;.toml</code>, where the tag is in lower case (
        <code>ar</code>, <code>fr</code>, <code>pt-br</code>). A file is a flat table from a <strong>message key</strong> to a text. The
        text in the contract is the default language, and a catalog need not be complete.
      </P>
      <CodeBlock title="services/bookings/messages/ar.toml" lang="toml">{`"bookings/NewBooking.atMost30Days" = "لا يمكن أن تتجاوز الإقامة ثلاثين يوما"
"veld/not-permitted" = "غير مسموح"`}</CodeBlock>
      <Table
        head={['What carries the text', 'Key']}
        rows={[
          ['an invariant of a model, an error or an event', <code>&lt;package&gt;/&lt;Decl&gt;.&lt;rule&gt;</code>],
          ['a require or an ensure with a name', <code>&lt;package&gt;/&lt;Service&gt;.&lt;endpoint&gt;.&lt;name&gt;</code>],
          ['an unnamed one', <><code>.require</code> or <code>.ensure</code>: every unnamed one of an endpoint shares it, so name a statement to translate it on its own</>],
          ['the nth forbid of a policy', <code>&lt;package&gt;/&lt;Policy&gt;.forbid&lt;n&gt;</code>],
          ['a refused transition, a timed move before its time, a stale If-Match, a denial no forbid explains', <><code>veld/transition</code>, <code>veld/transition-not-due</code>, <code>veld/version</code>, <code>veld/not-permitted</code></>],
        ]}
      />
      <List>
        <li>
          The key of a rule is its id without <code>veld:</code> and without the <code>@hash</code>, so it stays the same when
          the expression changes. A catalog translates the message of an invariant, a <code>require</code>, an{' '}
          <code>ensure</code> and a <code>forbid</code>, and the four fixed texts. It does not translate the texts of validation
          issues (an issue has a <code>code</code>, and a client translates by it).
        </li>
        <li>
          <strong>The server chooses the language</strong> from <code>Accept-Language</code>, read once per request: entries in
          order of quality, <code>*</code> and a quality of <code>0</code> skipped, a tag matching the catalog of the same tag and then
          the one of its primary language (<code>pt-BR</code> matches <code>pt-br</code> and then <code>pt</code>, but{' '}
          <strong><code>pt</code> does not match a catalog <code>pt-br</code></strong>). No header, or no match, is the contract&apos;s text.
        </li>
        <li>
          An answer in which a message came from a catalog has <code>Content-Language</code>, the tag of that catalog. An
          answer none of whose messages came from one has none, even when a language was chosen. A server with catalogs
          gives every violation a <code>messageKey</code>.
        </li>
        <li>
          A <strong>replayed idempotent answer</strong> is sent with the bytes that were stored, in the language of the request
          that stored it: a replay is the same answer, not a new one.
        </li>
        <li>
          A client gets the catalogs as data (<code>messages.ar</code>), and the violations of its local check have{' '}
          <code>messageKey</code>, so an app can show its own language without asking the server.
        </li>
      </List>
      <CodeBlock title="One request" lang="text">{`POST /bookings   Accept-Language: ar-EG, en;q=0.5     {"nights": 45}

422  Content-Language: ar
{ ..., "violations": [ { "rule": "veld:bookings/NewBooking.atMost30Days@...", ...,
    "messageKey": "bookings/NewBooking.atMost30Days", "message": "لا يمكن أن تتجاوز الإقامة ثلاثين يوما" } ] }`}</CodeBlock>
      <Info>
        <code>veld check</code> reports a catalog that is not a flat table of strings or not named like a language tag (
        <code>E1301</code>), a key no rule of the member has (<code>W1301</code>, with the nearest key as help), and a rule with a
        message that a catalog lacks (<code>W1302</code>). <code>veld fmt</code> does not touch catalogs and{' '}
        <code>veld diff</code> ignores them: a text is not a contract.
      </Info>

      <Sub id="platform-retention">Retention: @retain</Sub>
      <List>
        <li>
          <code>@retain(days(n), since: f, then: delete | anonymize)</code> on a model. The duration is a whole number of
          days, 1 or more. <code>f</code> is a <code>datetime</code> or <code>date</code> field of the model: the moment from which it
          counts (a value without it is kept). <code>anonymize</code> needs at least one <code>@pii</code> field. It is{' '}
          <code>E1310</code> otherwise, and it is not inherited.
        </li>
        <li>
          <strong>Veld does not delete anything.</strong> It knows no database. A server target gets{' '}
          <code>retentionPlan</code>, data that lists for each model its <code>afterMs</code>, the <code>since</code> field, what
          comes <code>then</code> and, for <code>anonymize</code>, the wire paths of the <code>@pii</code> fields. You implement{' '}
          <code>RetentionJobs</code> over your own store, and run the generated function from a job.
        </li>
      </List>
      <CodeBlock title="TypeScript" lang="ts">{`const jobs: RetentionJobs = {
  async delete(model, before) { return db.deleteWhere(model, 'checkedOutAt', before); },
  async anonymize(model, before, fields) { return db.nullFields(model, fields, 'checkedOutAt', before); },
};

// from a scheduled job: before = now - 30 days for each entry of retentionPlan
const report = await runBookingsApiRetention(jobs);   // one { model, then, before, changed, error? } per entry`}</CodeBlock>
      <P>
        A failure of one entry does not stop the others: it is in the report. <code>veld export retention [-o FILE]</code>{' '}
        writes the data inventory as Markdown: every model with a <code>@pii</code> or <code>@secret</code> field, those
        fields, how long it is kept and what happens then, or &quot;kept without limit&quot;, and where it travels (the
        endpoints and events that can contain it). The lint <code>L0017</code> warns about a model with a{' '}
        <code>@pii</code> field and no <code>@retain</code>.
      </P>
      <CodeBlock title="Shell" lang="bash">{`veld export retention -o data-inventory.md`}</CodeBlock>
      <Warn>
        The inventory and the plan describe what the contract says. They do not know your backups, your logs or your
        analytics tables, and they are not by themselves compliance with any regulation.
      </Warn>
      <P>
        <code>veld diff</code> judges retention by what it does to whoever relies on the data: adding <code>@retain</code>,
        a shorter duration, another <code>since</code> field, or <code>anonymize</code> becoming <code>delete</code> is
        possibly breaking; removing it, a longer duration, or <code>delete</code> becoming <code>anonymize</code> is
        compatible.
      </P>
    </Section>
  );
}
