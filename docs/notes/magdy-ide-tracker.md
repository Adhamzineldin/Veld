# Tracker: IDE and developer experience for Veld 2 (Magdy)

This file is the state of the work, so that it can continue after an interruption. It is updated and
committed after every task. Git is the authority on commits; a result here names how it was obtained.

- Branch: `magdy/ide-v2-finish`, based on `master` at `f6cd23a1`. Local only: nothing is pushed.
- Rules: no push, no pull request, no publishing, no change of the original checkout, no `--force`,
  no snapshot accepted without a human.

## Phases

| Phase | State | Commits |
|---|---|---|
| 0 Audit and integration | done | `f65b4f4b` `6a64dbd4` `b55c0a97` `4e927aa3` `3596c851` (the five earlier commits) |
| 1 Rename safety | done | `84b954b7` `4838462c` |
| 2 Navigation, references, rename | done | `2a009392` |
| 3 VS Code and the CLI | done | `0b88a2c0` |
| 4 JetBrains | done | `24aac06e` |
| 5 Live diagnostics and lint | done | `6605a1cf` |
| 6 Quick fixes | done | `bac473c4` |
| 7 Projects, symbols, protocol | done | `7f77b7dc` |
| 8 Lockfile and CI | done | `9169f6ca` `69b9d7ee` |
| 9 Release packages | done | `3157bdad` |
| 10 Clean install, demo, docs | in progress | `29426b44` `5aac5c08` `41432092` `0016806a` |
| 11 Integration and review | pending: needs a push and the team | |

## Now

- [x] Run the Java, Rust, CLI and xtask suites again in a path without spaces, with the network on
- [x] Install the npm package for real, from a local mirror, and start the server through it
- [x] Test the language features inside IntelliJ, not only in VS Code (`29c259a3`)
- [x] Final audit of the whole branch by a second reader, and its fixes (list below)
- [ ] A second reader for the fixes of the audit (`34b02b2f..a487a596`)
- [ ] Rebuild the candidate at the final commit; install both packages in real editors
- [ ] Release smoke report and notes for the documentation owner
- [ ] Pull request summaries and the final engineering report

## Findings of the final audit

| # | Finding | State |
|---|---|---|
| 1 | Contracts outside the directory of their `veld.toml` are given to the loose folder: false errors, and a rename that breaks the contract | fixed in `a1f9d9c5` |
| 2 | A rename in a directory that two projects share breaks the second one | fixed in `a1f9d9c5`: the rename is refused, and both projects follow the file |
| 3 | One catalog error or `E0206` blocks every rename, with an empty reason | fixed in `64481b83` |
| 4 | A rename leaves the old name in `issues[].path` of an example | fixed in `64481b83` |
| 5 | VS Code: cancelling leaves a `post-generate` hook running and blocks the commands | fixed in `3971629b` |
| 6 | VS Code: one failed start blocks every later restart | fixed in `3971629b` |
| 7 | Problems of an outside project stay after its last file is closed | fixed in `a1f9d9c5` |
| 8 | An unlisted member, a deep `veld.toml` and one below `build` are ignored without a word | fixed in `a1f9d9c5` |
| 9 | The guides describe a beta upload that the marketplace refuses | fixed in `a487a596` |
| 10 | The release job of the plugins has a token that can write | fixed in `a487a596` |
| 11 | JetBrains: a relative path setting starts a program of an untrusted project | fixed in `91d5a96a` |
| 12 | The translation check of a rename matches a part of a package name | fixed in `64481b83` |

Found while fixing them, and fixed too:

- While a `veld.toml` was broken, every import of its contracts was reported as unknown (`a1f9d9c5`).
- JetBrains: a changed path turned the server off for good when no Veld file had been opened in the
  window yet (`91d5a96a`).

A second look at the fixes (`34b02b2f..a487a596`) was stopped before it reported. Their own tests
pass, but nobody else has read them yet.

## Results

| Check | Where | Result |
|---|---|---|
| Java generator | no space in the path | 372 passed, 0 failed |
| Command line and `xtask` | no space in the path | 438 passed, 0 failed |
| Rust generator | no space in the path | 283 passed, 1 failed: the broker test needs `cmake`, which is not installed here. With it: passed |
| Broker adapters against live Kafka and RabbitMQ | | not run: no broker here. They compile against the real clients |
| `--prove` (5 tests) | | skipped: no SMT solver here; CI installs Z3 on Linux |
| Tests against a running registry (3) | | not run, as in CI on Windows |
| JetBrains plugin | IntelliJ 2024.3.5 and 2026.1 | 26 of 26 in each, none skipped (at `a487a596`) |
| VS Code extension | unit | 34 of 34 (at `a487a596`) |
| VS Code extension, from source | 1.85.0 and 1.151.1 | 7 of 7 in each (at `a487a596`) |
| Language server and the crates it uses | this folder | all pass; clippy, format and `codegen --check` are clean (at `a487a596`) |
| VS Code package, installed | 1.85.0 and 1.151.1 | 7 of 7 in each (candidate of `0016806a`) |
| npm package, installed from a mirror | path with a space and an accent | server starts through npm's `veld.cmd`, ends, no process left |

## Interruption of 2026-12-24

The computer restarted at 09:13 during the last check of Phase 10. The working tree was clean at
`0016806a`; nothing was lost. The run of the whole workspace had ended at 09:12: 3935 passed and 211
failed. The causes:

| Failures | Cause | Kind |
|---|---|---|
| Java suites | `javac` reads an unquoted path with a space (`D:/Work Projects`) as a flag | this folder |
| Rust suites, `examples_e2e`, `impl_cli` | the crates of generated servers are not downloaded and the run was offline | this run |
| `plugin_cli` (4) | the test's command line splits a path at its space | this folder |
| `xtask` (1) | the run had started before `29426b44` changed the grammar; passes at that commit | this run |
| one Spring test | it read a file of the Maven cache while another process downloaded it | this run |

The proof is the run in a path without spaces, under "Results".
