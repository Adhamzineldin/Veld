import { CodeBlock, Section, Sub, P, Info, Warn, List, Table } from './shared';

export default function RuntimeConfig() {
  return (
    <Section id="runtime-config" title="Runtime config">
      <P>
        Some values differ per deployment and not per generation: the address of a service a target calls, and how
        strictly a server checks its own output. Every target gets one <strong>runtime config</strong>: a generated
        type that holds exactly those values, a check that reports every problem at once, and a helper that fills
        it from environment variables <em>whose names you choose</em>. Generated code reads no environment variable
        on its own. The reference is <code>spec/runtime-config.md</code>.
      </P>

      <Sub id="runtime-config-settings">What is a setting</Sub>
      <Table
        head={['Path', 'Type', 'Required', 'In the runtime config of']}
        rows={[
          [<code>services.&lt;service&gt;.url</code>, 'absolute http or https URL', 'yes', 'a client target, for each service it covers; a server target with clients = true, for each service in consumes'],
          [<code>rules.output</code>, <>strict, audit or off</>, <>no (default <code>strict</code>)</>, 'a server target whose contract has rules'],
        ]}
      />
      <P>
        Functions are not settings: the fetch implementation, token providers, fact loaders and the clock stay in
        the hooks. A broker has no setting either: you give a broker adapter a client you configured. A target with
        no path has no runtime config, and its output is what it was before.
      </P>

      <Sub id="runtime-config-code">The generated code</Sub>
      <P>
        The type is named after the target: the target <code>orders-api</code> gets <code>OrdersApiRuntime</code>. These are
        the names in TypeScript; Java and Rust use the same words in their casing (a builder and{' '}
        <code>fromMap</code> in Java, a <code>serde::Deserialize</code> struct with <code>check</code>, <code>from_map</code> and{' '}
        <code>from_env</code> in Rust).
      </P>
      <CodeBlock title="TypeScript, a server that consumes iam and payments and has rules" lang="ts">{`export interface OrdersApiRuntime {
  rules?: { output?: 'strict' | 'audit' | 'off' };
  services: { iam: { url: string }; payments: { url: string } };
}

export function checkRuntime(value: unknown): OrdersApiRuntime;
export function fromEnv(names: OrdersApiRuntimeEnv, env?: Record<string, string | undefined>): OrdersApiRuntime;
export function createClients(runtime: OrdersApiRuntime, options?: ClientOptions): { iam: IamClient; payments: PaymentsClient };`}</CodeBlock>
      <CodeBlock title="Starting a server" lang="ts">{`const runtime = fromEnv({
  'services.iam.url': 'IAM_URL',            // the names are yours
  'services.payments.url': 'PAYMENTS_URL',
  'rules.output': 'VELD_RULES_OUTPUT',
});

const handler = createOrdersHandler(impl, hooks, runtime);       // the runtime config is the last argument
const { iam, payments } = createClients(runtime, { auth: { bearer: () => token } });`}</CodeBlock>
      <List>
        <li>
          You may build the object any way you like: your own settings module, a JSON or YAML file, a secrets manager.{' '}
          <code>checkRuntime(value)</code> checks any value. <code>fromEnv</code> reads the variables you named; an empty
          variable counts as not set.
        </li>
        <li>
          The server entry takes the runtime config as its last argument, after the hooks, and each framework
          adapter does the same. The argument is optional exactly when the type has no required path.{' '}
          <code>createClients</code> gives each client its URL and passes your <code>options</code> to every client.
        </li>
        <li>
          Java: <code>OrdersApiRuntime.builder().iamUrl(&quot;http://iam:3001&quot;).rulesOutput(...).build()</code>. With{' '}
          <code>framework = &quot;spring&quot;</code> the adapter also generates a <code>@ConfigurationProperties</code> class, so the
          settings bind from <code>application.yml</code>; its prefix is the option <code>runtime-prefix</code> (default{' '}
          <code>veld</code>).
        </li>
        <li>
          Rust: any <code>serde</code> source fills the struct (a TOML or JSON file, <code>figment</code>, <code>config</code>
          ), and <code>check</code> runs the checks <code>serde</code> cannot.
        </li>
      </List>

      <Sub id="runtime-config-check">The check</Sub>
      <P>
        Every way of building a runtime config ends in the same check, and every generated function that receives
        one runs it first, so a problem is found when the application starts, not at the first request. The check
        collects <strong>every</strong> problem and fails once, with an error that lists them in path order.
      </P>
      <CodeBlock title="One error, every problem" lang="text">{`VeldConfigError: invalid runtime config: rules.ouput is not a setting; services.iam.url is missing; services.payments.url must be an http or https URL`}</CodeBlock>
      <Table
        head={['Problem', 'Message']}
        rows={[
          ['a required path is absent or empty', <code>&lt;path&gt; is missing</code>],
          ['a URL is not an absolute http or https URL', <code>&lt;path&gt; must be an http or https URL</code>],
          ['a value outside its list', <code>rules.output must be &quot;strict&quot;, &quot;audit&quot; or &quot;off&quot;</code>],
          ['a key the type does not have', <code>&lt;path&gt; is not a setting</code>],
          ['in fromEnv: the variable is not set', <code>&lt;path&gt; is missing (environment variable NAME is not set)</code>],
        ]}
      />
      <P>
        The error is <code>VeldConfigError</code> in TypeScript, <code>VeldConfigException</code> in Java and{' '}
        <code>ConfigError</code> in Rust. An unknown key is a problem and is never ignored, so a misspelt{' '}
        <code>rules.ouput</code> cannot leave a server in a mode nobody chose. The test handler (
        <code>testing = true</code>) takes no runtime config: it calls no consumed service and must start without an
        address for one.
      </P>

      <Sub id="runtime-config-schema">The JSON Schema</Sub>
      <P>
        <code>veld export runtime-schema [&lt;target&gt;] [-o FILE]</code> writes the JSON Schema (draft 2020-12) of one
        target&apos;s runtime config, so that Helm values, a ConfigMap or a CI step can be validated before a deploy. It has{' '}
        <code>additionalProperties: false</code> at every level, <code>format: &quot;uri&quot;</code> on URLs and an{' '}
        <code>enum</code> on lists, and it is deterministic. Without a target the workspace must have exactly one
        target with a runtime config. The schema is a first filter: the check in the generated code is the one that
        decides.
      </P>
      <CodeBlock title="Shell" lang="bash">{`veld export runtime-schema orders-api -o runtime.schema.json`}</CodeBlock>

      <Sub id="runtime-config-removed">What it replaced</Sub>
      <Warn>
        An earlier beta resolved a client&apos;s address in other ways. These are gone: a project that relied on one
        needs the runtime config instead.
      </Warn>
      <Table
        head={['Removed', 'Now']}
        rows={[
          [<>The environment fallback <code>VELD_&lt;SERVICE&gt;_URL</code> in a client</>, <>Name your own variables in <code>fromEnv</code></>],
          [<>A <code>base-url</code> compiled into the client from <code>veld.toml</code></>, <>The <code>services.&lt;service&gt;.url</code> setting. <code>base-url</code> stays a key of <code>[service]</code> with one meaning: the <code>servers</code> entry of the OpenAPI export</>],
          ['A client without a URL', <>The <code>baseUrl</code> option of a client is required. <code>createClients</code> fills it</>],
          [<><code>rules: &#123; output &#125;</code> in the hooks object</>, <>The setting <code>rules.output</code> of the runtime config</>],
        ]}
      />
      <Info>
        A server that consumes nothing and has no rules has no runtime config at all, and its generated files are
        what they were before.
      </Info>
    </Section>
  );
}
