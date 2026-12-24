# Handover: the editor plugins of Veld 2

For the reviewers (Adham: language server, CI, release; Mohamed: quick fixes; Shahd: documentation
and demo) and for whoever releases. The state of the work is in [magdy-ide-tracker.md](magdy-ide-tracker.md).

## The candidate

Built from `d97a16fb`, the last commit that changes code, with `distribution/package.sh`. The files are
in `dist/` of the worktree on the computer it was built on. Git ignores that folder.

| File | SHA-256 |
|---|---|
| `veld-jetbrains-2.0.0.zip` | `a7375718bbeba0d6aa6181cc51039da7443894abaf07d58f37bc3c0b80b8b584` |
| `veld-vscode-2.0.0.vsix` | `2d03825d53edc38259b8323bea7e5ef920d1f49b7c52c7943781f207b12fd342` |
| `veld-x86_64-pc-windows-msvc.zip` | `e28ad2ad1ca8ca66bf6551937617e381ef2efe9a4c18c094f0890110febca235` |

Another build may have other checksums. Compare a file with the `SHA256SUMS` made with it.

The Windows program is a debug build for tests. Release builds, for every system, come from
`release.yml`.

## Smoke report

PASS means that it ran on Windows 11 on 2026-12-24, with the packages above where a package is named.

| What | VS Code 1.85.0 and 1.151.1 | IntelliJ IDEA 2024.3.5 and 2026.1 |
|---|---|---|
| The package installs and loads | PASS, installed in a new profile | PASS in 2026.1, installed in a new profile; 2024.3.5 by the test sandbox |
| The server starts, and ends with the editor | PASS | PASS |
| Program found on `PATH`, through npm's `veld.cmd`, and by a path with spaces and accents | PASS | PASS |
| A missing program, a script and Veld 1 are explained | PASS | PASS |
| Colours of the grammar | PASS | PASS |
| An error while typing, its quick fix, and the error gone | PASS | PASS |
| Definition and references in other files | PASS | PASS |
| Rename into rules and other files | PASS | PASS |
| Completion and formatting | PASS | PASS |
| Commands: check, dry run, generate, check generated | PASS in the editor | Registered with the right arguments; one started for real. The menu itself was not clicked |
| Watch, and its end | PASS in the editor | The command line only |
| An edited generated file is refused and kept | PASS in the editor | The command line only |
| Several projects, a second folder, its removal | Server sessions in tests | Server sessions in tests |
| A cancelled command leaves no process; a wrong program does not block the next start | PASS | A changed path: PASS. The stop button was not clicked |
| Nothing starts in a project that is not trusted | VS Code turns the extension off | PASS |
| macOS and Linux | BLOCKED: CI must run, which needs a push | BLOCKED: the same |

How it was tested: `npm run test:host` for VS Code, `./gradlew test testNewestIde` and `verifyPlugin`
for IntelliJ, `cargo test` for the server and the command line. The tracker has the numbers.

## Demo

Ten minutes, the same in both editors. The contract is small enough to type.

1. Install: `code --install-extension veld-vscode-2.0.0.vsix`, or Settings, Plugins, gear, Install
   Plugin from Disk. `veld --version` must say 2.
2. Open a folder with these two files.

   ```toml
   # veld.toml
   [service]
   name = "shop"

   [server]
   emitter = "node"
   framework = "express"
   out = "server/generated"

   [client]
   emitter = "typescript"
   out = "web/generated"
   ```

   ```veld
   // contracts/orders.veld
   /// The state of an order.
   enum Status { open, paid }

   /// An order of a customer.
   model Order {
     /// Its id.
     id: uuid
     /// What it costs.
     total: decimal
     /// Whether it is paid.
     status: Status

     rule positive: total > 0
   }

   /// Orders of the shop.
   @auth(none)
   service Orders at "/orders" {
     /// One order.
     get "/{id}" one(id: uuid) -> Order | NotFound
   }
   ```

3. Change `status: Status` to `status: Statu`. The error `E0205` appears while you type. Apply its
   quick fix, "replace `Statu` with `Status`".
4. Hover `Order` in the endpoint, go to its definition, and list its references.
5. Rename the field `total` to `price`. The rule changes with it.
6. Rename `Order` to `Status`. It is refused, and the message says why.
7. Remove the spaces before `id: uuid` and format the file.
8. Run Validate, then Generate (Dry Run): it lists files and writes none. Run Generate, then Check
   Generated Code Is Up To Date.
9. Add a line to `server/generated/index.ts` and generate again. Veld refuses, names the file, and
   your line is still there. Do not use `--force` in the demo: delete the line instead.

## Known limits

The READMEs of [VS Code](../../editors/vscode/README.md) and
[JetBrains](../../editors/jetbrains/README.md) list them for users. For the team:

| What | Owner |
|---|---|
| Quick fixes are missing for an enum default without its dot (`E0304`), a misplaced statement word (`E0003`) and a missing brace (`E0004`): the compiler attaches no fix | Mohamed |
| `veld check` prints `shop/orders.veld` for `contracts/orders.veld`: the package, not the folder. The JSON has the real path. An editor cannot open the printed one | Adham |
| The JSON names a message catalog `contracts/messages/ar.toml`, though it is `messages/ar.toml` | Adham |
| The toolchain tests of Java and of plugins fail in a folder with a space in its path (`D:/Work Projects`): `javac` gets the path without quotes | Adham |
| `minimatch` below `vsce` has a moderate advisory. It is a build tool and is not shipped | Magdy, with the next `vsce` |
| JetBrains APIs in use: three are deprecated, not removed, and the one that says whether a project is trusted is experimental. The Plugin Verifier finds the plugin compatible with both versions | Magdy, when 2024.3 is dropped |
| A name in a file that several projects or packages read is not renamed: the rename would see one of them. Its references list the uses in all | by design |
| `veld check` names the wrong file for a lint finding when two packages have a file of one name, because a finding carries no package (`apps/veld/src/commands/check.rs`). The editors name the right one | Adham |
| `tests/toolchain/ts/no_validate.ts` ends with `process.exit(0)`. Node 24.14 on Windows crashes there after a `fetch` (40 of 40 times, also without Veld), so `validate_false_skips_runtime_validation_per_version` fails. With `process.exitCode = 0` it does not. CI has Node 22 | Adham |
| A beta is not put on the marketplaces, because its plugins already have the version of the final release | Adham, if betas should be there: give the plugins a version of their own |

## Pull requests

The texts, the order and what to look at are in [magdy-ide-pull-requests.md](magdy-ide-pull-requests.md).

## What only the team can do

- Push the last commits and open the requests; let CI run on Linux and macOS.
- Review, merge, tag, and publish to the marketplaces ([VS Code](../../editors/vscode/PUBLISHING.md),
  [JetBrains](../../editors/jetbrains/PUBLISHING.md)) with the accounts of the project.
- Install the published packages once more on a clean computer.
