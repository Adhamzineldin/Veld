import { CodeBlock, Section, P, Info, List, Table } from './shared';

export default function Microservices() {
  return (
    <>
      <Section id="microservices" title="Microservices: workspaces and consumes">
        <P>
          A workspace is a root <code>veld.toml</code> that lists its members, and one{' '}
          <code>veld.toml</code> per member next to its code. Each service says which others it calls with{' '}
          <code>consumes</code>. <strong>Cycles are legal</strong>: services may call each other, and
          modules may import each other's types across services.
        </P>
        <CodeBlock title="examples/microservices/veld.toml" lang="toml">{`[workspace]
name = "nexusbank"
members = ["backend/*", "web"]

# Node servers use Express unless a service says otherwise.
[workspace.defaults.server.node]
framework = "express"`}</CodeBlock>
        <CodeBlock title="examples/microservices/backend/account-service/veld.toml" lang="toml">{`# accounts and transactions consume each other. Cycles are legal.
[service]
name = "accounts"
contracts = "../../contracts/accounts"
consumes = ["iam", "transactions"]
owners = ["team-accounts"]`}</CodeBlock>
        <P>
          The contracts import across services with <code>use</code>.{' '}
          <code>accounts</code> declares a <code>Statement</code> that holds{' '}
          <code>Transaction[]</code>, while <code>transactions</code> imports <code>Account</code>:
        </P>
        <CodeBlock title="contracts/accounts/accounts.veld" lang="veld">{`use transactions:transactions.{Transaction}

/// An account together with its latest transactions.
/// \`Transaction\` comes from the \`transactions\` service, which in turn imports \`Account\`.
model Statement {
  account: Account
  recent: Transaction[]
}`}</CodeBlock>
        <P>
          Targets of different languages can sit in one workspace. In the <code>microservices</code>{' '}
          example, four servers are Node (Express, Fastify, Hono) and the <code>transactions</code> service
          is Java on the JDK adapter, with a React client for the web app that covers every service. A typed
          error crosses every hop: a transfer from an unknown account on the Java service calls the Node{' '}
          <code>accounts</code> service, which raises <code>NotFound</code>. Java turns it into its own{' '}
          <code>NotFound</code>, and the React app receives the typed class.
        </P>
        <CodeBlock title="Targets (excerpts, each in the veld.toml of its member)" lang="toml">{`# backend/account-service/veld.toml: the framework comes from the workspace defaults
[server]
name = "accounts-api"
emitter = "node"
out = "src/generated"

# backend/transaction-service/veld.toml: a Java server (JDK HTTP server adapter, no dependencies)
[server]
name = "transactions-api"
emitter = "java"
framework = "jdk"
out = "src/main/java"

[server.options]
package = "com.nexusbank.transactions"

# web/veld.toml: one TypeScript client with React hooks for the web app, covering every service
[app]

[client]
name = "web"
emitter = "typescript"
framework = "react"
out = "src/generated"`}</CodeBlock>
        <List>
          <li><code>consumes</code> entries must name existing services (<code>E0702</code>). Listing the service itself is the warning <code>W0701</code>.</li>
          <li>A server serves its own service. An app&apos;s clients take <code>uses = [...]</code> and default to every service.</li>
          <li><code>veld generate accounts-api</code> generates one target by name. In a member&apos;s directory <code>veld generate</code> works on that member; <code>-p accounts</code> picks one from anywhere, and <code>--affected --since origin/master</code> takes the members a change can have affected.</li>
        </List>
      </Section>

      <Section id="ms-clients" title="Service clients">
        <P>
          Every server target also gets a generated client for each consumed service, in the server's own
          language, under <code>&lt;out&gt;/clients/&lt;service&gt;/</code>. Set <code>clients = false</code> on
          the target to opt out. In TypeScript <code>createClients(runtime, options)</code> builds all of them, each
          with its address from the <a href="#runtime-config">runtime config</a>:
        </P>
        <CodeBlock title="examples/microservices/backend/account-service" lang="ts">{`import { createAccountsHandler, createClients, fromEnv } from '@veld/accounts-api';

// The addresses are settings of the runtime config; the variable names are yours.
const runtime = fromEnv({
  'services.iam.url': 'IAM_URL',
  'services.transactions.url': 'TRANSACTIONS_URL',
});

const { iam, transactions } = createClients(runtime, { auth: { bearer: () => token } });
const profile = await iam.getProfile({});
const page = await transactions.getHistory({ accountId, query: { page: 1, size: 5 } });`}</CodeBlock>
        <P>
          In Java the same clients are packages under <code>&lt;base&gt;.clients.&lt;service&gt;</code>, imported
          like any other class.
        </P>
        <CodeBlock title="Java" lang="java">{`import com.nexusbank.transactions.clients.accounts.accounts.client.AccountsClient;
import com.nexusbank.transactions.transactions.server.TransactionsService;`}</CodeBlock>
      </Section>

      <Section id="ms-base-urls" title="Service addresses">
        <P>
          A generated client is told where its service is. There is one way, and it is explicit: the{' '}
          <code>baseUrl</code> option of the client is required, and the runtime config fills it.
        </P>
        <Table
          head={['How', 'Example']}
          rows={[
            ['The runtime config of the target, from names you choose', <code>createClients(fromEnv(&#123; 'services.orders.url': 'ORDERS_URL' &#125;))</code>],
            ['Straight into the client', <code>new OrdersClient(&#123; baseUrl: 'http://orders:3001' &#125;)</code>],
          ]}
        />
        <Info>
          Generated code reads no environment variable on its own: an earlier beta looked at{' '}
          <code>VELD_&lt;SERVICE&gt;_URL</code> and at a <code>base-url</code> compiled into the client, and a client could be
          built without any address. All three are gone. <code>base-url</code> in <code>veld.toml</code> now only feeds the{' '}
          <code>servers</code> entry of the OpenAPI export. See <a href="#runtime-config">Runtime config</a> for the check, which
          reports every missing or malformed address when the application starts.
        </Info>
      </Section>

      <Section id="ms-libraries" title="Shared libraries">
        <P>
          Shared contracts live in a <code>[library]</code> member. A library has no endpoints
          and no target. Its declarations are generated into every target that uses them. Because a shared
          error is declared once, it has one signature everywhere.
        </P>
        <CodeBlock title="examples/library-package (excerpts)" lang="toml">{`# veld.toml (the root)
[workspace]
name = "shop"
members = ["contracts/common", "orders", "invoices", "web"]

# contracts/common/veld.toml
[library]
contracts = "."

# orders/veld.toml
[service]
contracts = "../contracts/orders"`}</CodeBlock>
        <CodeBlock title="contracts/orders/orders.veld (excerpt)" lang="veld">{`use common:errors.{PlanLimitReached, Unavailable}
use common:money.{Money, PageQuery}

service Orders at "/orders" {
  /// Places an order.
  post "/" createOrder(body: CreateOrder) -> Order | PlanLimitReached | Unavailable
}`}</CodeBlock>
        <P>
          An <code>Unavailable</code> raised by one service is recognised by code generated for the other.
          An error declared in a library is matched together with the service that raised it, so the client
          writes <code>Unavailable.matches(e, 'invoices/Invoices')</code>.
        </P>
      </Section>
    </>
  );
}
