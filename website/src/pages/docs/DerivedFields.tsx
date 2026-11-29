import { CodeBlock, Section, Sub, P, Info, Warn, List } from './shared';

export default function DerivedFields() {
  return (
    <Section id="rules-derived" title="Derived fields">
      <P>
        A total that is always the sum of its lines should not be sent by the caller and trusted. Write it as
        an expression after <code>=</code> and the server computes it. The reference is{' '}
        <code>spec/rules.md</code> section 17.2.
      </P>
      <CodeBlock title="shop.veld" lang="veld">{`model Item {
  price: decimal
  qty: int
  line: decimal = price * qty
}

model Cart {
  items: Item[] @length(max: 100)
  discount: decimal = 0
  subtotal: decimal = sum(items, i => i.line)
  total: decimal = subtotal - discount
  rule totalIsNotNegative: total >= 0
}

model Receipt {
  id: uuid
  total: decimal
}

service Shop at "/shop" {
  /// The caller sends items and a discount; the server computes the rest.
  post "/checkout" checkout(body: Cart) -> 201 Receipt
}

example "a total is computed from the lines" {
  checkout(body: { items: [ { price: 10.50, qty: 2 } ], discount: 1 })
    returns { total: 20.00 }
    -> ok { total: 20.00 }
}`}</CodeBlock>
      <List>
        <li>
          A field whose <code>=</code> is followed by one literal (<code>discount: decimal = 0</code>) has a default.
          Followed by any other expression it is <strong>derived</strong>. A literal in parentheses is an
          expression.
        </li>
        <li>
          The expression sees the other fields of the same value, with the scope of an invariant: no{' '}
          <code>now</code>, no facts. It may read other derived fields; a cycle is <code>E0960</code>. A derived field
          must be required and may not be <code>@readonly</code> or have <code>@example</code> (<code>E0961</code>), and
          the type of the expression must fit the field (<code>E0902</code>).
        </li>
        <li>
          <strong>Nobody supplies a derived value.</strong> A value the caller sends is ignored and replaced.
          The server computes it after the defaults and before the invariants (step 5), so{' '}
          <code>rule totalIsNotNegative</code> reads the computed total. A handler&apos;s answer, a declared error, a
          stream item and a published event are completed before the output rules, so your handler need not
          fill them in. A fact is completed after it is loaded.
        </li>
        <li>
          An expression that fails (a division by zero) leaves the field absent and is a violation of the field:{' '}
          <code>422</code> in a request, the <a href="#rules-output">output mode</a> in an answer.
        </li>
        <li>
          In an example a derived field is never written (<code>E0952</code>); it is computed, and a pattern after{' '}
          <code>ok</code> may compare it. <code>validate = false</code> does not switch derived fields off: computing
          them is part of what the server does.
        </li>
      </List>

      <Sub id="rules-derived-code">What the generated code gives you</Sub>
      <List>
        <li>
          <strong>The handler&apos;s type</strong> makes a derived field optional in what it returns (TypeScript:{' '}
          <code>CartOutput</code>), and the type a client sends has no derived field (<code>CartInput</code>). What a handler
          or a client reads is the plain interface, with the field required.
        </li>
        <li>
          <strong>One function per declaration</strong> computes a value&apos;s derived fields, in every target, clients
          included: <code>Cart.derive(draft)</code> in TypeScript, in the target&apos;s casing elsewhere. It is the code the
          server runs, so a form can show the total while the user types.
        </li>
        <li>
          A client takes a derived value from a response as it is and never recomputes it: the server&apos;s contract may
          be newer than the client.
        </li>
      </List>
      <CodeBlock title="TypeScript" lang="ts">{`const draft = { items: [{ price: '10.50', qty: 2 }], discount: '1' };
const shown = Cart.derive(draft);   // a copy with line, subtotal and total computed`}</CodeBlock>
      <Warn>
        A derived field is not a stored column. The value on the wire is what the server computed from the other
        fields, and changing the expression changes what old rows show. <code>veld diff</code> calls a changed
        expression possibly breaking, and so a field that becomes derived, because what callers send for it is now
        ignored without an error.
      </Warn>
      <Info>
        Every type but <code>duration</code> may be derived. The three server targets (<code>node</code>,{' '}
        <code>java</code>, <code>rust</code>) generate derived fields, and <code>veld check --prove</code> leaves a derived
        field open (the solver may pick any value of its type).
      </Info>
    </Section>
  );
}
