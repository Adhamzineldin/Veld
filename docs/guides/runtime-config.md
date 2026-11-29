# The typed runtime config

Some values change per deployment and not per generation: the address of a service you call, and how strictly a server checks its own answers. Veld gives every generated target one **runtime config** for them: a generated type that holds exactly those values, a check that reports every problem at startup, and a helper that fills it from environment variables whose names you choose.

The normative text is [`spec/runtime-config.md`](../../spec/runtime-config.md); the generated names per language are in [`spec/targets/typescript.md`](../../spec/targets/typescript.md) section 5h, [`spec/targets/java.md`](../../spec/targets/java.md) section 14 and [`spec/targets/rust.md`](../../spec/targets/rust.md) section 15.

**Status.** All three generators write it. None of it has been run against a real deployment yet: the tests are written and have not been run. Read it as the design the generated code follows.

## This changed every generated client

If you generated a client with an earlier build, read this section before you upgrade.

- **A client no longer finds its own address.** It does not read `VELD_<SERVICE>_URL`, and it does not use the `base-url` of `veld.toml`. The `baseUrl` option is required: a TypeScript client constructor needs the property, a Java client has no constructor without options, and a Rust client fails when `base_url` is not set.
- **The server entry has one more argument**, the runtime config, in every server that calls another service or has rules. In TypeScript it is the last argument: `createBookingsHandler(impl, hooks, runtime)`.
- **`rules: { output }` is gone from the hooks.** The output mode is now `rules.output` of the runtime config (see [business rules](rules.md#how-strict-the-server-is-about-its-own-answers)).
- `base-url` stays a key of `[service]` with one meaning: the `servers` entry of the OpenAPI export.

The snapshots and the committed output of every client change with this, on purpose. A server that has no rules and calls nothing has no settings, and its bytes do not change.

## What is a setting

A setting is plain data a deployment chooses. Functions are not settings: the fetch implementation, token providers, fact loaders and the clock stay hooks.

| Path | Type | Required | Where |
|---|---|---|---|
| `services.<service>.url` | an absolute `http` or `https` URL | yes | a client target, one per service it covers; a server target, one per service in `consumes` |
| `rules.output` | `strict`, `audit` or `off` | no, `strict` | a server target whose contract has rules |

`<service>` is the service's name as the workspace spells it (`card-service`). A trailing `/` of a URL is dropped. A broker is not a setting: the application gives a broker adapter a client it configured itself (see [events](events.md#9-brokers)), so addresses and credentials never pass through generated code. Generated code reads no environment variable of its own.

## One type per target

The type is named `<Target>Runtime`: the target's name in Pascal case and `Runtime` (the target `accounts-api` gives `AccountsApiRuntime`). The target name must be set; a target with settings and no name is `E0802`.

| | TypeScript, Node | Java | Rust |
|---|---|---|---|
| The type | an interface in `runtime.ts` | an immutable class with a builder, in `<base>.runtimeconfig` | a struct that derives `serde::Deserialize`, in `src/runtime_config.rs` |
| The check | `checkRuntime(value)` | `build()` of the builder | `check(&self)` |
| From a nested value | `checkRuntime(value)` | `fromValue(Object)` | `from_value(&serde_json::Value)`, or any `serde` source followed by `check` |
| From a flat map of paths | none | `fromMap(Map<String, String>)` | `from_map(&BTreeMap<String, String>)` |
| From environment variables | `fromEnv(names, env?)` | `fromEnv(Map<String, String> names)` | `from_env(&[(&str, &str)])`, `from_env_with(names, &dyn Fn(&str) -> Option<String>)` |
| Every client of the target | `createClients(runtime, options?)` | `<Target>Clients.create(runtime, options)` | `clients(&runtime, options)` |

### TypeScript

This is `examples/microservices/backend/account-service/src/main.ts`, a service that calls `iam` and `transactions`:

```ts
import { createAccountsHandler, createClients, fromEnv, toExpress } from '@veld/accounts-api';

// The names of the variables are this service's choice.
const runtime = fromEnv({
  'services.iam.url': 'VELD_IAM_URL',
  'services.transactions.url': 'VELD_TRANSACTIONS_URL',
});

// One client per consumed service, all with the same options.
const clientsFor = (token: string) => createClients(runtime, { auth: { bearer: () => token } });

app.use(toExpress(createAccountsHandler(impl, { auth: { bearer: authenticate } }, runtime)));
```

The generated interface has one member per setting, sorted by key (`rules` before `services`). A nested object is optional exactly when it has no required path. `fromEnv` reads `process.env` where it exists; a browser build passes its own object as the second argument. There is no reader of a flat map in TypeScript: a nested object is what a TypeScript program has.

`createClients` checks the runtime first, then builds one client per service with the same options and the URL from `services.<service>.url`. A `baseUrl` you put in the options is ignored. There is no per-service override: build that one client by hand.

A client built directly keeps working as long as it is given `baseUrl`:

```ts
const client = new HelloClient({ baseUrl: 'http://localhost:3000' });
```

The server entry takes the runtime config last. The argument is optional exactly when no path is required (a server whose only setting is `rules.output`). A NestJS module takes it as `forRoot({ ..., hooks, runtime })`.

### Java

From `examples/microservices`, the transactions service:

```java
TransactionsApiRuntime runtime =
    TransactionsApiRuntime.fromEnv(
        Map.of(
            "services.accounts.url", "VELD_ACCOUNTS_URL",
            "services.iam.url", "VELD_IAM_URL"));
VeldHandler handler =
    TransactionsHandler.create(
        service, new TransactionsHooks(service::authenticate), runtime);
```

The builder has one method per path in camel case without `services`: `iamUrl("http://iam:3001")`, `rulesOutput(RuleWalk.OutputMode.AUDIT)`. `fromMap` takes the paths as keys, so a `Properties` file works. `fromValue(Object)` takes the nested maps a JSON or YAML parser gives. Every way ends in the same check and throws `VeldConfigException`, an unchecked exception with `problems()`.

`<Target>Clients.create(runtime, options)` builds one client per service. With `framework = "spring"` the adapter also writes `<Target>RuntimeProperties`, a `@ConfigurationProperties` class (prefix `veld`, or the target option `runtime-prefix`), so the settings bind from `application.yml`: `veld.services.iam.url`. A service name with a `-` cannot be written as an environment variable there, because Spring's relaxed binding drops the dash; use `application.yml`.

### Rust

The struct is plain data, so any `serde` source fills it: a TOML or JSON file, `figment`, `config`, `envy`. A path segment that is not a Rust identifier is renamed for `serde`.

```rust
let runtime = BookingsRuntime::from_env(&[
    ("services.iam.url", "IAM_URL"),
    ("services.payments.url", "PAYMENTS_URL"),
])?;
let handler = BookingsHandler::create(service, hooks, &runtime)?;
```

`create` takes `&<Target>Runtime` last (`Option<&<Target>Runtime>` when nothing is required) and returns a `Result`, because the check runs first. `clients(&runtime, options)?` builds every client on the crate's default transport (`reqwest` or `ureq`) and returns a `Result` too. Plain `serde` reports a wrong type or an unknown key in its own words, one at a time; `from_value`, `from_map` and `from_env` give the texts below.

## The check

Every way of building a runtime config ends in one check, and every generated function that receives one runs it first. A problem is found when the program starts, not at the first request. The check collects every problem and fails once, with an error that carries the list (`VeldConfigError`, `VeldConfigException`, `ConfigError`).

| Problem | Message |
|---|---|
| a required path is missing or empty | `<path> is missing` |
| a URL is not an absolute `http` or `https` URL | `<path> must be an http or https URL` |
| a value outside its list | `<path> must be "strict", "audit" or "off"` |
| a key the type does not have | `<path> is not a setting` |
| `fromEnv`: the named variable is not set (required paths only) | `<path> is missing (environment variable <NAME> is not set)` |

The error text is `invalid runtime config: ` and the problems in path order, joined with `; `. The texts are the same in every language. An unknown key is a problem and is not ignored, so a misspelt `rules.ouput` cannot leave a server in a mode nobody chose. An empty environment variable counts as not set.

## `veld export runtime-schema`

```bash
veld export runtime-schema accounts-api -o accounts-api.runtime.schema.json
```

It writes the JSON Schema (draft 2020-12) of one target's runtime config, so that Helm values, a Kubernetes ConfigMap or a CI step can be checked before a deploy. For the accounts service:

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "additionalProperties": false,
  "properties": {
    "services": {
      "additionalProperties": false,
      "properties": {
        "iam": { "properties": { "url": { "format": "uri", "minLength": 1, "pattern": "^[Hh][Tt][Tt][Pp][Ss]?://", "type": "string" } }, "required": ["url"], "type": "object" }
      },
      "required": ["iam"],
      "type": "object"
    }
  },
  "required": ["services"],
  "title": "AccountsApiRuntime",
  "type": "object"
}
```

(The real output lists every service and prints one key per line; this is shortened.) Without a target name the workspace must have exactly one target with a runtime config, or the command is `E0803` and lists them. The schema is a first filter: it cannot say the whole URL rule, which the generated check does. It takes the selection flags of `generate` (`-p`, `--workspace`, `--affected`).

## What was removed

- **The environment fallback.** `VELD_<SERVICE>_URL` is not read by any generated client. If your deployment sets these variables, your own startup code now reads them, and passes the values to `fromEnv`. The example `examples/microservices` still sets the same variable names; the difference is that its `main.ts` and `TransactionServiceMain.java` name them.
- **The compiled-in URL.** `base-url` no longer reaches generated code.
- **A client without a URL.** See the top of this guide.
- **`rules: { output }` in the hooks object.** Set `rules.output` in the runtime config. A server that has rules only through the services it calls has no output mode: the mode governs what the server itself answers.

Moving an existing project is mechanical: add the runtime config to the server entry, and give each directly built client its `baseUrl`.

## The test handler takes no runtime config

The test handler (`testing = true`, see [testing with examples](testing.md)) calls no other service and must start without an address for one, so `veld test --live` needs nothing but the handler. Its output mode is set on its own entry (a member of its hooks in TypeScript, an argument of `create` in Java), the one place outside the runtime config where a mode is set.

## Where to go next

- [Microservices](microservices.md): consumed services and where a client sends requests.
- [`spec/runtime-config.md`](../../spec/runtime-config.md): the choices the implementation made where the text was silent (section 9.1).
