# Changelog

All notable changes to Veld are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## Unreleased

Restores the v1 features that 2.0.0-beta.1 dropped and the owner kept (see [`docs/v1-parity.md`](docs/v1-parity.md)).

### Changed (breaking)

- **The layout of `veld.toml` is a workspace** (`spec/workspace.md`): a root file with `[workspace]` and one small `veld.toml` per member (`[service]`, `[app]` or `[library]`) next to its code, or one file with a single member. `[server]` and `[client]` tables replace `[[targets]]`, and `out` defaults per emitter. A file in the earlier layout (`[project]`, `[services.*]`, `[libraries.*]`, `[[targets]]`) is the error `E0709`, which says what to write instead; there is no converter. Generated files, manifests and `veld.lock.ir.json` are unchanged. See [`docs/guides/workspaces.md`](docs/guides/workspaces.md).

### Added

- **Kotlin and Swift clients** (`emitter = "kotlin"`, `emitter = "swift"`) for Android, the JVM, iOS and macOS: typed models, errors and calls, Server-Sent Events and WebSockets, and the contract's rules, derived fields, state machines, policies and messages on the device. No library is needed; Kotlin takes OkHttp when you ask for it (`framework = "okhttp"`). `veld init --client kotlin` and `--client swift` set them up. See [the mobile guide](docs/guides/mobile.md).
- **`--format json`** on every command that ends: one document (`veld.cli/1`) with the exit code, the diagnostics, the messages and the command's result ([`spec/agent-cli.md`](spec/agent-cli.md)). Diagnostics carry **fix-its**, edits a tool can apply: the did-you-mean, a missing import, an unused import. The language server offers the same ones as quick fixes.
- **`veld context`** prints the contract compactly, for a context window. **`veld impact`** says whom a change reaches: the members of the workspace, the packages in the registry that depend on it, and the generated files. **`veld guard`** finds generated files that were edited by hand; `--staged` is for a pre-commit hook, and paths are for the edit hook of an agent.
- **`veld generate --stubs`** writes a file with failing handlers for each interface your server does not implement yet, and never touches a file that exists. **`veld check --impl`** compiles your server with its own compiler (`tsc`, `javac`, `cargo`) and names the operations without a handler (`E1401`) and the facts without a loader (`E1402`).
- **`veld mcp`** offers `check`, `context`, `impact` and `generate` to a coding agent as MCP tools. The **Veld skill** ([`skills/veld/SKILL.md`](skills/veld/SKILL.md)) teaches an agent to work with contracts; the npm and pip packages carry it.
- **`veld export mcp`** writes the endpoints as MCP tools for an AI agent: names, JSON Schema arguments, and the rules and errors in words ([`spec/mcp.md`](spec/mcp.md)). With the option `mcp = true` the `typescript` client also has a server (`serveMcp`) that calls them through the generated clients, so an agent acts as its user and meets the same rules. **`@agent(hidden)`** keeps an endpoint out of the tools.
- **`veld diff --format markdown`** is the comment of a pull request: breaking changes first, with the members and teams that use what changed.
- **Members**: `-p`/`--package`, `--workspace` and the current member select what `generate`, `watch`, `clean`, `setup` and `test` work on; `veld generate --affected --since <ref>` selects the members a change can have affected and says why; `owners` appear in `veld diff` and `veld check --graph=json`. New diagnostics `E0709` to `E0712`.
- **Website playground** (`/playground`): the real engine compiled to WebAssembly (`crates/veld-wasm`: compile, generate, format, OpenAPI export). Editor with live diagnostics, example presets, target picker, file tree, copy and zip download, offline after first load. `cargo test -p veld-wasm` proves every example and preset is byte-identical to the CLI, and `npm run test:wasm` replays that through the built `.wasm`.
- **Lint** inside `veld check`: every v1 rule (unused model, empty service, empty model, empty constant, missing description, deprecated endpoint and field, file naming) plus the case rules of `spec/language.md` section 8. Codes `L0001` to `L0013`, levels `off`, `warn` or `error` under `[lint]` in `veld.toml`.
- **"Did you mean" suggestions** on unknown types, modules, packages, annotations, imports and enum variants, also across modules and packages (`Usr` suggests `User` of another module together with the `use` line).
- **Go to symbol in workspace** in the editors: declarations and their members by name.
- **`prefix`** in `[project]` and `[services.<name>]`, prepended to every service prefix in the IR.
- **`consumes = ["*"]`** (every other service).
- **Dependency graph** (`veld check --graph text|dot|json`) with cycles reported.
- **Breaking-change gate** on `generate` (`--strict`, `--accept-breaking`) and a **stale-output check** (`generate --check`, with `--diff`).
- **`veld doctor`** checks the project, its contracts, targets, plugins, registry and the tools the targets need (`mvn` or `gradle` only for Java server targets that build with them).
- **Registry commands** `veld registry info`, `search`, `versions` and `token create`.
- **Post-generate hooks** (`[hooks] post-generate`).
- **Reconnect with exponential backoff** for WebSocket and SSE (`reconnect: { initialMs, maxMs, retries }`, `Last-Event-ID` for SSE) in the TypeScript and Java clients: off by default in the plain clients, on by default in the React and Vue stream hooks.
- **`validate = false`** target option for `node`, `typescript` and `java`: skips run-time request validation, keeps the types.
- **Query options without a dependency**: the target option `query-options = true` of the `typescript` client writes `<package>/queries.ts` with query keys, query options and mutation options as plain objects for TanStack Query, SWR or your own hooks. The generated code imports no query library.
- **Workspace `veld init`** asks per service for a base URL and which services it calls (`consumes`), with the flags `--base-url SERVICE=URL` and `--consumes SERVICE=a,b`. Nothing is consumed unless asked for.
- **`createClients(opts)`** in the TypeScript client barrel, and a deterministic **`README.md`** in the output of every target.
- apt/rpm (nfpm), Chocolatey and Scoop packages are built from the release archives.

### Fixed

- The language server keeps navigation available in readable workspace members when another member's contracts directory is missing. It refreshes readers after directory moves and refuses renames that may break shared contracts or translation bindings.
- An editor that opens a contract just before finishing LSP initialization keeps its unsaved buffer and can finish starting the server.
- `veld watch` missed a file that was saved while it was regenerating.
- The TypeScript client refused a request body that lacks a required `@readonly` field, which the server ignores. Its local check now reads a request as the server does.
- `veld diff --against <ref>` reported every path as changed in a workspace with a route `prefix`.
- **`same()` no longer compares by data alone.** The TypeScript `same(a, b)` fell back to canonical bytes for ordinary values, so two different models with identical fields compared equal, against `spec/ir.md` 5.4. Values now carry their declaration signature in non-enumerable symbols (client decode, server binding, `Model.of`); `same` needs it on both sides and throws a `TypeError` naming the fix when one is missing. `Model.same(a, b)` still accepts plain objects. The Java `Veld.same` compares lists and maps element by element and never equals a value without a signature.
- The language server shows the full route (project and service prefix) in hover.
- **Find references and rename cover more contract usages.** Both follow a name into rules, examples, sagas, events, channels and the `{id}` of a path; before, most uses there were not listed and a rename left them behind. Fields, facts, policies, channels and handlers can be renamed too. A rename is compiled in memory before it is offered, and refused with the reason when it would break the contract, change what another name means, orphan a translation in `messages/`, or cannot be checked because a file does not parse. `body` and `query` parameters keep their names, which decide where they are read. Renaming a field, an enum variant or a query parameter changes the wire format, as editing it by hand does: `veld diff` reports it.
- **The VS Code extension starts an npm-installed Veld on Windows.** It resolves `veld.path` once, for the server, the commands and the tasks, to the native program behind `veld.cmd`, and never through a shell. It says so when the program is missing, is Veld 1, or is a script it cannot start. Commands save changed contracts first and can be cancelled; tasks run in the project's directory (`cwd`); the check on save looks at the file that was saved; restarts leave one server.
- **The JetBrains plugin starts an npm-installed Veld on Windows** the way the VS Code extension does, and says why when it cannot. A changed executable path restarts the server. The plugin no longer carries its own Kotlin library, which could clash with the one of the IDE. It is tested in IntelliJ IDEA 2024.3 and 2026.1.
- **The editors show what `veld check` shows**: lint findings with the levels of `[lint]`, examples that cannot be completed (`E0953`), imports of packages that are not a direct dependency (`E0206`) and problems of message catalogs, while you type. Names from installed registry packages resolve.
- **Every folder and project of an editor window is served by itself.** The language server read only the first folder, and ignored a `veld.toml` below it. Now each `veld.toml` that is not a member of another is its own project, found above and below the folders; folders can come and go. Problems show before a file is opened, and changes on the disk are seen in every editor.
- A quick fix that is a guess is never marked as preferred, so no editor applies it unasked. Fixes and renames name the version of the text they are for. An unknown request is answered with the standard error `-32601`.
- **A rename in the editors keeps the results of `veld test`.** The path of an expected issue (`path: "body.rows[0]"`) is renamed along, and a rename that would change the result of an example is refused.
- **Contracts outside the directory of their `veld.toml`** (`contracts = "../contracts"`) belong to their project in the editors. A directory that several projects or packages read is kept up to date in all of them, references list the uses in each, and no name in it is renamed. While a `veld.toml` has a mistake nothing is renamed in its project, nor in a file outside of it that the project reads or may read.
- **Cancelling a command in VS Code** also stops the `post-generate` hook it was running, and a program that could not be started no longer keeps the server or the commands away until the window is reloaded.
- **The JetBrains plugin starts nothing for a project that is not trusted**, because `veld generate` runs the hooks of the project. A changed executable path no longer turns the server off when no Veld file is open.
- Contracts have colours in the JetBrains plugin. The grammar was loaded, but its keywords, strings and comments were shown as plain text.
- The words of events, sagas, policies and examples (`event`, `channel`, `carries`, `else`, `absent`, ...) have the colour of keywords in the editors. Many had none.
- The "Use it:" block printed after `generate` aligns its columns for any target name length.

### Decisions

- The lint rule `file-naming-convention` uses `user_model.veld` where v1 used `user.model.veld`, because a dot is not valid in a module path.

## 2.0.0-beta.1

Veld 2.0 is a rewrite in Rust with a new contract language. It is a beta: the language is specified
in [`spec/language.md`](spec/language.md) and may still change before 2.0.0.

### Breaking changes

- **New language.** v1 `module`, `action`, `import`, `description:` and `method:` blocks are replaced by
  `model`, `enum`, `error`, `union`, `service ... at "/prefix"`, endpoints such as
  `get "/{id}" getOrder(id: uuid) -> Order | NotFound`, and `use pkg:module.{Name}`. v1 syntax is
  error `E0001`.
- **New config.** `veld.config.json` is replaced by `veld.toml` ([`spec/config.md`](spec/config.md)).
  `[[targets]]` have a `role` (`server` or `client`), an `emitter` and an `out`.
- **Rust binary.** `veld` is a single self-contained binary. The Go toolchain is no longer needed.
- **Generators.** Built in: `node` (server), `typescript` (client), `java` (server and client). The v1
  backends for Python, Go, C#, PHP and Rust, and the Dart, Kotlin, Swift, Svelte, Vue and Angular
  clients are not part of 2.0. They can be written as emitter plugins.
- **Commands.** `validate` is now `check`. `ast` is gone. `veld export openapi` replaces the v1
  `openapi` command. The lock file is
  `veld.lock.ir.json`, and `.veld.lock.json` and `.veld-cache.json` are no longer used.
- **Errors are declarations.** An error is `error Name STATUS { fields }` and is listed in the response
  position of an endpoint. `NotFound`, `Unauthorized`, `ValidationError` and the other prelude errors
  need no declaration.
- **Wire format.** `long` is a decimal string on the wire, and every error response is
  `application/problem+json`.
- **Archived.** The v1 Go code, its docs and its examples moved to [`archive/v1/`](archive/v1). The
  Go, NuGet and Composer distribution channels are not maintained for 2.0; apt/rpm, Chocolatey and Scoop packages are built from the release archives.

### Highlights

- **Signature-based equality.** Every declaration has a compiler-computed signature that generators
  embed verbatim. `same()` compares signatures, operation and canonical bytes, so the same `NotFound`
  is the same in every generated copy and every language ([`spec/ir.md`](spec/ir.md) section 5).
- **Microservices.** Workspaces with `[services.*]`, `[libraries.*]` and `consumes` (cycles are legal),
  a generated client per consumed service, and servers of different languages in one workspace.
- **Zero runtime dependencies** in generated code. Framework adapters (express, fastify, hono,
  node:http, Spring Boot) use structural types or the chosen framework only.
- **Deterministic and non-destructive output.** Staged writes with a manifest. `veld generate
  --dry-run` shows what would change. Unsupported features fail loudly with `E0801`.
- **Tooling.** `fmt`, `diff` (breaking-change detection), `export openapi`, `export ir`, a language
  server (`veld lsp`) with a VS Code extension, emitter plugins (`veld plugin new`, `plugin test`) and
  a package registry (`add`, `install`, `publish`).
- **Examples** under [`examples/`](examples) with committed, test-checked output.
- **Releases** for Linux (x64, arm64), macOS (x64, arm64) and Windows (x64), with `SHA256SUMS`.


## v1 (archived, frozen at tag `v1-final`)

### Changed

- `veld generate`, `veld watch` and `veld ci` stage generated files and commit them only when the whole run succeeds. A contract that fails to parse or validate leaves the previous output, the cache and `.veld.lock.json` untouched. Veld never deletes or overwrites files it did not write. Each output directory records what Veld wrote in `.veld-manifest.json`. See [docs/guides/generated-output.md](docs/guides/generated-output.md). (B-006, ADR-007)
- `veld clean` deletes only the files listed in the manifest and keeps `.veld.lock.json` unless `--lock` is given. A non-empty output directory without a manifest is left alone and the command fails. (B-009)
- `veld generate --dry-run` lists the files it would create, update or delete per resolved output directory, and writes nothing, including `.veld-cache.json`. (B-009)
- Output directories that are or contain the config directory, a contract directory, the working directory, the home directory or a filesystem root, or that already contain `.veld` files, are refused for every command and workspace entry. The old rule in config, which only looked at the last path segment, is gone. (B-008)
- The generated `README.md` is written only into the entry's own output directories and says that files you add are never touched.
- Hand-edited generated files that are no longer produced are kept with a warning instead of being deleted.

### Added

- `veld generate --overwrite-unmanaged` replaces files in the output directory that the manifest does not list.
- `veld clean --lock` also removes the breaking-change baseline.

### Fixed

- Breaking-change detection (`--strict`, `--force`, the interactive prompt) works again: the lock is no longer deleted before the comparison. (F-NODE-04)
- `veld init` no longer overwrites an existing `README.md` or contract files; it exits 1 and names them. (F-CLI-05)
- `types/index.ts` lists exports in a stable order, so the same contract always produces byte-identical output. (B-012, F-LEAD-01)
- `veld watch` and `veld ci` use the configured framework, validation, services and server SDK settings, like `veld generate`.
- Node backend: routes with a literal segment are registered before `:param` routes, so `GET /items/me` declared after `GET /items/:id` reaches its own handler and its middleware runs. This also applies to the plain JavaScript backend. (B-015, F-NODE-05)
- Node backend: a 5xx response always says `Internal Server Error` and the error is logged on the server. A 4xx keeps its message, and `code` is sent only for errors that declare a status. One shared `routes/_respond.ts` replaces the copy in every handler. (B-015, F-NODE-10)
- JavaScript and TypeScript clients (TypeScript, React, Vue, Svelte, Angular, plain JavaScript, Node service SDKs) URL-encode path parameters. (B-015, F-NODE-11)
- Node backend, TypeScript client and React hooks compile under `tsc --strict`. Query, headers and GET input reach the service as model instances (`Model.fromJSON`), and React hooks pass the input of GET actions. (B-015, F-NODE-06)
