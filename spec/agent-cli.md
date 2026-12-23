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
| `generate` | `{ "dry_run", "targets": [ { "name", "out", "created", "updated", "deleted", "unchanged", "conflicts": [path], "modified": [path], "stale": [ { "action", "path" } ] } ] }`. `stale` has entries with `--check` only |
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

Compiles the generated code together with the application's own handlers, with the target's own compiler (`tsc`, `javac`, `cargo check`), and reports in the words of the contract: `E1401` an operation without a handler, `E1402` a fact without a loader, `E1403` any other compiler error in a file that implements a generated interface. A missing compiler is a message, never a pass.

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
