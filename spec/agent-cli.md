# Machine-readable CLI (`--format json`)

Status: normative. The schema id is `veld.cli/1`. It is what a coding agent, an editor or a CI script reads instead of the text output. The language server uses the same fix-its.

## 1. Rules

- `--format json` is a global option. With it a command writes **exactly one JSON document to stdout**, whether it succeeds or fails, followed by a newline. Nothing else goes to stdout. Stderr may hold text for people and is not part of the contract.
- The exit code is the one the text form gives: `0` ok, `1` the contracts, config or files are at fault, `2` an internal or usage error.
- Nothing prompts. A command that would ask a question behaves as it does without a terminal.
- Paths use `/`. A path is relative to the workspace root when the file is inside it.
- A new optional member may appear within `veld.cli/1`. Removing or changing one makes `veld.cli/2`. A reader ignores members it does not know.
- Wrong arguments are reported by the argument parser on stderr with code `2`, before the format is known; they have no document.

## 2. The document

```jsonc
{
  "schema": "veld.cli/1",
  "command": "check",
  "ok": false,                  // exit_code == 0
  "exit_code": 1,
  "diagnostics": [ Diagnostic ],
  "messages": [ { "level": "error" | "warning", "text": "..." } ],   // what has no position in a contract
  "result": { ... } | null      // per command, section 4; null when the command stopped before it had one
}
```

## 3. Diagnostics and fix-its

```jsonc
Diagnostic = {
  "code": "E0205", "severity": "error" | "warning",
  "message": "unknown type `Bokking`",
  "file": "contracts/bookings.veld" | null,        // null: the workspace, not one file
  "range": Range | null,
  "labels": [ { "file", "range", "message" } ],
  "notes": [ "..." ],
  "help": "did you mean `Booking`?" | null,
  "fixes": [ Fix ]
}
Range = { "start": Position, "end": Position }     // end is exclusive
Position = { "line": 4, "column": 12, "offset": 73 } // line and column from 1, column in characters, offset in UTF-8 bytes
Fix  = { "title": "replace `Bokking` with `Booking`", "applicability": "safe" | "suggested", "edits": [ Edit ] }
Edit = { "file", "range", "old_text": "Bokking", "new_text": "Booking" }
```

- `safe`: applying it cannot change what a contract that already compiles means (removing an unused import). A tool may apply it without asking.
- `suggested`: the most likely intention (a did-you-mean, a missing import). An agent may apply it and must check again.
- `old_text` is the text the range holds. A tool that finds other text there must not apply the edit: the file has changed.
- The edits of one fix do not overlap and are applied together, last one first.
- Fixes of different diagnostics may overlap: apply one, then run `veld check` again.

## 4. `result` per command

| Command | `result` |
|---|---|
| `check` | `{ "services", "endpoints", "types" }`; with `--impl` also `"impl"` (section 5); with `--graph` only `{ "graph" }` |
| `generate` | `{ "dry_run", "targets": [ { "name", "out", "created", "updated", "deleted", "unchanged", "conflicts": [path], "modified": [path], "stale": [ { "action", "path" } ] } ] }`. `stale` has entries with `--check` only; with `--stubs` also `"stubs"` (section 9) |
| `diff` | `{ "against", "breaking", "changes": [ Change ] }` |
| `test` | `{ "passed", "failed", "skipped", "examples": [ { "name", "status", "ok", "file", "line", "detail": [line] } ] }` |
| `context` | the compact contract, section 6 |
| `guard` | `{ "checked", "violations": [ { "path", "target", "reason": "edited" \| "deleted" \| "generated", "contract_hint" } ] }`, section 7 |
| `impact` | `{ "against", "breaking", "changes": [ Change ], "registry": Registry, "files": [ { "target", "member", "out", "files": [ { "action", "path" } ] } ] }`, section 8 |
| `doctor` | `{ "checks": [ { "status", "title", "detail", "fix" } ] }` |
| `export` | `{ "content" }`: the exported document, unless it goes to a file |
| any other | `{ "output": [line] }`, what the text form prints as data, or `null` when it prints none |

```jsonc
Change = {
  "severity": "breaking" | "possibly-breaking" | "non-breaking", "kind", "subject", "message",
  "package",                       // the member whose contract changed
  "owners": [ "team" ],            // of that member
  "consumers": [ { "member", "dir", "relation": "consumes" | "uses" | "subscribes", "what": [ "operation or channel" ], "owners": [ "team" ] } ]
}
Registry = { "consulted": true | false, "asked": [ "@org/package" ], "reason": "..." | null,
             "dependents": [ { "on", "package", "version", "range" } ] }
```

`--format json` is refused, with a document that says so, for the commands that do not end (`watch`, `generate --watch`, `lsp`) and for `completions`, whose output is a shell script.

`--format markdown` exists for `diff` only. It is the comment of a pull request: the number of breaking changes, the breaking ones first with the members that use what changed and their teams, then the rest folded away.

## 5. `veld check --impl`

Compiles the application around each generated server with the target's own compiler and reports in the words of the contract. `--impl=<target>` checks one target. Clients and plugin targets have nothing to implement and are not checked.

| Code | Meaning |
|---|---|
| `E1401` | an operation or an event handler has no implementation, or only its stub |
| `E1402` | a fact has no loader, or only its stub |
| `E1403` | any other error of the compiler, with the compiler's own code and text |

`"impl": { "targets": [ { "target", "status": "ok" | "failed" | "stale" | "not-compiled", "tool", "problems" } ] }`

- What compiles the application: `tsc --noEmit` with the nearest `tsconfig.json`, from the application's own `node_modules`; `mvn compile` or `gradle compileJava` when there is a build file (the wrapper of the project first), else `javac`; `cargo check`.
- The file of such a diagnostic is a file of the application. A note says where the contract declares the member.
- Two things no compiler reports are found in the sources: an interface that nothing in the application names, and a stub that was never written (section 9).
- **Nothing that was not compiled is a pass.** Generated code that is out of date (`stale`), a missing compiler or build file (`not-compiled`) and an implementing file that the compiler was not given (left out of `tsconfig.json`, or without a `mod` line) are messages, and the exit code is `1`.
- `javac` names only the first missing method of a class. Veld adds the others that the class does not name, unless the class extends another one.

## 6. `veld context`

A summary of the contracts sized for a context window: services, endpoints with their errors and rules in the contract's own words, types, events. It prints and writes no file. `-p` selects members as for `generate`.

## 7. `veld guard`

Compares the generated files with what the last `veld generate` recorded in each target's manifest, so it needs no compiler and works when a contract is broken.

- Without arguments it checks every target: a file with other content is `edited`, a missing one is `deleted`. Line endings alone are not an edit.
- With paths it answers for files that are **about to be** edited: one that Veld owns is `generated`. An agent's edit hook calls it this way.
- `--staged` compares what the commit would hold (the git index), content and manifest alike, so a commit with regenerated output passes. A pre-commit hook calls it this way.
- `contract_hint` names the contracts folder to edit instead. A violation makes the exit code `1`.

## 8. `veld impact`

Who a change reaches: the changes since `--against` (a git ref, default `HEAD`), the workspace members that consume what changed, the published packages that depend on it, and the generated files that a `veld generate` would write. It writes nothing. Its exit code is `0` also when a change is breaking: `veld diff --strict` is the gate.

The registry is asked when a changed member is published (it has an organisation) and `--offline` is not given. When it was not asked or did not answer, `consulted` is `false`, `reason` says why, and the report covers the workspace only.

## 9. `veld generate --stubs`

After generating, writes one file for each generated interface that the application does not implement yet: the operations of a service, its fact loaders, its event handlers. `--stubs=<dir>` says where; without it they go to the application's source directory (next to the generated code when that lies inside `src`, `src/main/java` for Java).

- Each member fails when it is called, with the text `veld stub: <Service>.<member> is not written yet`. While that text is there, `check --impl` reports the member. Its comment holds the documentation of the contract, the route, what the handler gets, and the names of the `example` blocks that must pass.
- The files belong to the application. They are in no manifest, and **an existing file is never changed**. An interface whose name occurs in the application's sources gets no stub.
- `result.stubs` is `[ { "target", "implements", "path", "action": "create" | "keep" } ]`; with `--dry-run` nothing is written.

The loop of an agent: `generate --stubs`, write the handlers, `check --impl`, `test`, and `test --live` against a server with the test handler, until all pass.

## 10. `veld mcp`

The commands an agent needs, as a [Model Context Protocol](https://modelcontextprotocol.io) server on stdin and stdout (newline-delimited JSON-RPC). It is optional and has no logic of its own: a call runs the same program with `--format json` and returns the document of section 2, as `structuredContent` and as text.

| Tool | Arguments | Command |
|---|---|---|
| `check` | `paths`, `impl`, `strict` | `veld check` |
| `context` | `packages` | `veld context` |
| `impact` | `against`, `offline` | `veld impact` |
| `generate` | `target`, `dry_run`, `stubs`, `accept_breaking` | `veld generate` |

- All arguments are optional. One the tool does not have is error `-32602`. There is no argument for `--force`.
- A document with `"ok": false` is a normal result: the tool worked and the contracts are at fault. `isError` is `true` only when the program printed no document.
- `check`, `context` and `impact` are marked `readOnlyHint`. `generate` is not, and is neither destructive nor open-world.
- The project is found from the directory the server is started in, or with `--config`.
