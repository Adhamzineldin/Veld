# Endpoints as tools for an AI agent (`veld export mcp`)

Status: normative. The schema id of the document is `veld.mcp/1`.

The endpoints of a contract, described as tools of the [Model Context Protocol](https://modelcontextprotocol.io), so an AI agent can use the API your users use. This is the API **your service** offers. `veld mcp`, the server that lets a coding agent work on the contracts themselves, is in `spec/agent-cli.md` section 10.

## 1. The rule

An agent is a caller like any other. It acts as the user whose credentials it holds: the server runs the same policies, the same checks and the same limits, and answers the same errors. Nothing in this document gives an agent a right its user does not have, and nothing here is needed for the server to be safe.

## 2. What is offered

Every endpoint of the chosen services is a tool, in the order of the contract, except:

- **`@agent(hidden)`**, on an endpoint or on a whole service. The word keeps the endpoint out of the list and nothing more. It is **no access control**: an agent that holds a user's token can still send the request by hand. Use a policy to forbid something. The annotation changes no route, no signature and no generated client; `veld diff` does not report it.
- Endpoints that stream (`stream T`, server-sent events, NDJSON) and WebSocket endpoints: a tool call has one answer.

## 3. The document

`veld export mcp [-o FILE] [--service NAME]… [--force]` writes one JSON document, as `veld export openapi` writes its own.

```jsonc
{
  "schema": "veld.mcp/1",
  "tools": [ Tool ],                                       // each one as `tools/list` answers it
  "auth": [ { "scheme": "bearer", "tools": ["Bookings_createBooking"] } ]   // by scheme: none, bearer, basic, apiKey (with "header")
}
Tool = {
  "name": "Bookings_createBooking",
  "description": "…",
  "inputSchema": { … },
  "annotations": { "readOnlyHint", "destructiveHint", "idempotentHint", "openWorldHint" },
  "_meta": {
    "veld/operation": { "method": "POST", "path": "/bookings", "sig": "veld:bookings/Bookings.createBooking@…" },
    "veld/auth": { "scheme": "bearer" }
  }
}
```

- **Name.** `Service_endpoint`. When two exported services share a name, the package goes in front (`billing_Api_list`).
- **Description.** The `///` of the endpoint; what it returns and whether it needs a caller; the rules the server enforces, in words, in the order it runs them (facts, limit, policies, transition, `require`), each with its message, its expression and the error it answers; the declared errors with their `///`. Left out: a rule in audit (it refuses nothing), `ensure` (it binds the server), and the statuses `401` and `500`. A rule behind a flag says so.
- **`inputSchema`.** An object with one property for each parameter of the endpoint, named as in the contract, whatever its place in the request. Values are in wire form (`spec/ir.md`), and models are under `$defs`. A model has what a caller sends: no `@readonly` field, no tenant field, no derived field. Its invariants are in its description, its constraints are JSON Schema keywords. An endpoint with a version guard has the argument `ifMatch` (the bare version, without the quotes of an `ETag`), an `@idempotent` one has `idempotencyKey`, required when the contract requires it.
- **`annotations`.** `GET`, `HEAD` and `OPTIONS` are `readOnlyHint: true`. Everything else is `destructiveHint: true`, so a client that respects the hints asks its user first; `idempotentHint` is true for `PUT`, `DELETE` and `@idempotent`. They are hints of the protocol, not a protection.

The document is deterministic: the same contract gives the same bytes.

## 4. Auth

The document says which scheme each tool needs and never holds a credential. Whoever runs the tools adds the credential of the user the agent works for, where the model does not see it: not in a prompt, not as an argument.

## 5. A generated server (`mcp = true`)

With the target option `mcp = true` the `typescript` client also writes `mcp.ts` and `runtime/mcp.ts`, with no dependency. Every other file of the client stays the same but for the export in the barrel.

```ts
import { BookingsClient, serveMcp } from '@veld/web';

const bookings = new BookingsClient({ baseUrl, auth: { bearer: () => token } });
serveMcp({ bookings }, { name: 'bookings' });
```

- `mcpTools`: the tools of section 3. `McpClients`: one generated client for each service that has a tool.
- `serveMcp(clients, info?, io?)` serves over standard input and output, one JSON-RPC message on each line, and resolves when the input has ended and every call is answered. **Nothing else may write to standard output.**
- `mcpServer(clients, info?)` has `handle(message)`, which answers one message (`null` for a notification), for a transport of your own.
- **One server is one user.** Every call uses the clients it was given. For several users make a server for each, never one with a shared token.
- Methods: `initialize`, `ping`, `tools/list`, `tools/call`. Protocol versions `2024-11-05` to `2025-11-25`.

**A call** goes through the generated client, with its local check, its deadline, its flags and its retries. The answer is the value in wire form, as text and, when it is an object, as `structuredContent`; an endpoint without a result answers `Done.`

**A failed call** is an answer with `isError: true`, so the agent can correct itself:

| What happened | `structuredContent` |
|---|---|
| an argument that is unknown or missing | `{ "error": "InvalidArguments", "message" }`; nothing is sent |
| an error of the contract, from the server or from the client's own check | `{ "error": "RoomFull", "status": 409, "data": { "capacity": 2 } }`, and `violations` (`message`, `path`, `fields`) when there are any |
| any other status | `{ "error": "HttpError", "status" }`, without the body |
| no answer | `{ "error": "TransportError", "message" }`, without the cause |

An unknown tool, a hidden one included, is the JSON-RPC error `-32602`. An exception that is none of these is `-32603` without its text, so nothing internal reaches the model.

Not covered: a call cannot be cancelled by `notifications/cancelled` (it ends with its deadline), and there are no progress messages, resources or prompts.

## 6. Tests

`crates/veld-tools/tests/mcp.rs` holds the document against `tests/toolchain/contract/mcp.veld`. `crates/emitters/node/tests/mcp.rs` compiles the generated server for every contract of the toolchain tests and drives it with `tests/toolchain/ts/mcp_server.ts`. `examples/bookings/web/test/agent.ts` is an agent that knows only the tools: it books and pays a room on the running server and is refused with the same errors as the web app (`cargo test -p veld --test examples_e2e bookings`).
