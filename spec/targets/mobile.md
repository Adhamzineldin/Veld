# Mobile client targets: what `kotlin` and `swift` share

Status: normative for the built-in `kotlin` and `swift` generators. Both have the role `client` only. What a language spells differently is in `kotlin.md` and `swift.md`; everything here holds for both. Where this page is silent, `typescript.md` (client sections) decides: the same contract gives the same wire behaviour, the same errors with the same signatures and the same canonical bytes in every target.

## 1. Hard rules

- **Client only.** A request for the role `server` is `E0803`.
- **Zero runtime dependencies.** Generated code imports the language's standard library and the platform only. The one exception is the Kotlin `okhttp` framework (`kotlin.md` section 6), which the user chooses.
- **Signatures verbatim.** Every declaration and operation `sig` of the IR is embedded as it is. No generator computes one.
- **Unsupported is `E0801`.** A feature is declared in `capabilities()` only when its output compiles with the real compiler and is covered by a round trip or a vector.
- **Deterministic.** Two runs give the same bytes. No timestamp, absolute path or host name.
- **No address and no environment.** `baseUrl` is a required constructor argument. A client reads no environment variable and the contract's `base-url` is not compiled in (`spec/runtime-config.md`).

## 2. Capability matrix

`yes` means declared and tested; `n/a` means the gate never asks a client for it (`veld_codegen::checked_features`). Anything else is `E0801` at the first use.

| Feature | Kotlin | Swift | What the client does |
|---|---|---|---|
| `unions`, `constraints`, `consts`, `page`, `bytes` | yes | yes | typed models; constraints checked before sending |
| `auth`, `headers`, `middleware` | yes | yes | bearer, basic, API key and header parameters; middleware is the server's |
| `streaming_sse` | yes | yes | typed stream, resume with `Last-Event-ID`, optional reconnect |
| `streaming_ws` | `okhttp` only | yes | typed channel; Kotlin without `okhttp` is `E0801` (the JVM library of Android has no WebSocket) |
| `rules_invariants`, `rules_derived` | yes | yes | checked before sending, offline, with the server's exact message |
| `rules_endpoint` | yes | yes | the server's to enforce; the typed error arrives like any other |
| `rules_transitions`, `rules_timed` | yes | yes | `nextStates`, `canTransition` helpers |
| `rules_policies` | yes | yes | policy functions and `can<Operation>` |
| `rules_flags`, `rules_rollout` | yes | yes | a flagged rule needs its flag; an audited rule is not enforced locally |
| `rules_version`, `idempotency`, `sagas` | yes | yes | `ifMatch` and idempotency key per call; the answer's `ETag` |
| `timeouts`, `limits`, `slo` | yes | yes | the timeout is the default deadline of the call; one `429` is waited out (`platform.md` section 5); `retryOnLimit` turns that off |
| `tenancy` | yes | yes | a `@tenant` field is never sent |
| `messages` | yes | yes | catalogs of rule messages, by language |
| `events` | yes | yes | nothing: a client generates nothing for events |
| `events_delivery`, `events_outbox`, `visibility`, `audit`, `retention` | n/a | n/a | the server's own |

The matrix is a claim, so a test holds it: `tests/capabilities.rs` of each crate compares `capabilities(Role::Client)` with the rows above.

## 3. Values

| Veld | Rule for both targets |
|---|---|
| `long` | a 64-bit integer in code, a decimal **string** on the wire |
| `decimal` | exact; the text is significant (`1.50` is not `1.5` in canonical bytes) |
| `float` | canonical text is the ECMAScript shortest form (RFC 8785); NaN and infinities are refused |
| `datetime` | any offset accepted, canonical form is UTC with `Z`; no precision is lost |
| `uuid` | canonical form is lower case |
| `bytes` | padded base64 on the wire |
| unknown enum value | a decode error (`VeldTransportError`), never a silent default |
| unknown members | ignored when decoding an answer |
| `null` for a field that is optional or has a default | a decode error, as `spec/language.md` section 5.3 says: only a field of type `json` has the value `null` |
| a missing field with a default | the default, at every depth, in an answer and in a value that is read back |
| `@readonly`, `@tenant` and derived fields | left out of every request at every depth: inside lists, maps, unions, optional and recursive models, query objects and WebSocket messages |

`canonical(value)` reproduces `tests/wire/jcs.json` and `tests/wire/models.json` byte for byte. `same(a, b)` is `spec/ir.md` section 5.4: signature, operation (errors) and canonical bytes, never type identity.

## 4. Errors

Three kinds, as in every target: the typed error of the contract (`sig`, `op`, `status`, `title`, `data`), `VeldHttpError` (`status`, `body`: a non-2xx answer that is no declared error) and `VeldTransportError` (no usable answer). A request that breaks a constraint or an invariant fails locally with the contract's `ValidationError`, `op` set, before anything is sent, unless `validate` is off.

## 5. Offline rules

The model checks and helpers are pure functions: they need no client, no network and no clock except `now`, which is always an argument with a default. They print through the shared `veld_codegen::expr` traversal and reproduce the vectors of `tests/rules/core`. An app without a connection shows the exact message the server would send.

## 6. Tests every change must keep green

1. The shared conformance suite and the capability matrix above.
2. A compile with the real compiler, warnings as errors, of every fixture contract, and of every example in the generated `README.md`.
3. A round trip of the compiled client against the generated **Node** server: success, every declared error, `ValidationError`, auth, headers, paging, SSE and WebSocket.
4. The wire goldens (`tests/wire`) and the rule vectors (`tests/rules/core`).
5. Equality across two separately generated packages.

Without the toolchain a test is skipped with a message; with `VELD_REQUIRE_TOOLCHAINS=1` it fails.
