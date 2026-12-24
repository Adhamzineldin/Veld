# Tracker: IDE and developer experience for Veld 2 (Magdy)

This file is the state of the work, so that it can continue after an interruption. It is updated and
committed after every task. Git is the authority on commits; a result here names how it was obtained.

- Branch: `magdy/ide-v2-finish`, based on `master` at `f6cd23a1`. It exists only on this
  computer. (`182c7fda` was on GitHub on 2026-12-24 from 12:16 until about 13:38.) No pull request is
  open and CI has not run for the branch.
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
| 10 Clean install, demo, docs | done | `29426b44` `5aac5c08` `41432092` `0016806a` `29c259a3`, the audit fixes below |
| 11 Integration and review | prepared: texts and a clean trial merge; the rest needs the team | [pull requests](magdy-ide-pull-requests.md) |

## Now

Nothing is left that can be done on this computer without the team. The next steps:

- [ ] Push the branch and open the pull requests, when Magdy decides so
- [ ] CI on Linux and macOS, and a dry run of `release.yml`
- [ ] Reviews, merge, release, and an installation of the published packages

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

## Findings of the second reading

The same reader looked at the fixes above (`34b02b2f..182c7fda`), then at the fixes of these findings.
The twelve fixes hold for the cases they were made for. What was left:

| # | Finding | State |
|---|---|---|
| 13 | While a `veld.toml` has a mistake, contracts outside its directory go to another project, and a rename breaks the first | fixed in `ffbc61bc`, and for a mistake in the line itself in `2bb35307` |
| 14 | Two packages of one workspace that read one directory: a rename changes one of them | fixed in `ffbc61bc` |
| 15 | VS Code: a file that is no program blocks every command until the window is reloaded | fixed in `e5bfa236` |
| 16 | The problems of the last project stay when it leaves the window | fixed in `ffbc61bc` |
| 17 | An error in any file turns the example check of a rename off without a word | fixed in `412c2abd` and `bb2e9d74` |
| 18 | A change takes 735 ms to be reported in a workspace of 120 packages with 1200 files | fixed in `ffbc61bc`: 145 ms (debug build) |
| 19 | References in a shared directory list the uses of one project | fixed in `ffbc61bc`, for names of modules in `2bb35307` |
| 20 | A `veld.path` that is not a text is taken for an empty one | fixed in `e5bfa236` |
| 21 | A folder whose URI ends with a slash is searched although a project reads it | fixed in `2bb35307` |
| 22 | While one `veld.toml` has a mistake, a healthy project that it only mentions gets no hover and no definition | fixed in `d97a16fb` |
| 23 | A workspace that was broken from the start: the default contracts of its members are not known to be its own | fixed in `d97a16fb` |
| 24 | Four tests pass without the code they are about | fixed in `412c2abd` and `e5bfa236` |

The reader saw each of these fixes except `d97a16fb`. That one was tested with the reader's own
scripts, and nobody else has read it.

Accepted: a `veld.toml` that is broken since the window was opened, whose text does not name its
contracts at all, while they lie inside another project. A rename there is offered. Refusing it would
stop every rename in a window with one broken `veld.toml` anywhere, such as a test fixture.

## Results

Everything is on Windows 11, on 2026-12-24.

| Check | Commit | Result |
|---|---|---|
| Every test of the workspace, on a trial merge with `master` at `bbe3e0ea`, in a path without spaces | `2bb35307` | 4,172 passed, 1 failed, in 213 suites. Documentation tests pass |
| The suites with the change after it: `veld-lsp` and `veld`, on the same merge | `d97a16fb` | still running when this was committed |
| `clippy -D warnings` for the workspace, format, `codegen --check` | `d97a16fb` | clean |
| VS Code extension, unit | `d97a16fb` | 35 of 35 |
| VS Code package, installed, in 1.85.0 and 1.151.1 | `d97a16fb` | 7 of 7 in each |
| JetBrains plugin in IntelliJ 2024.3.5 and 2026.1 | `d97a16fb` | 26 of 26 in each, none skipped |
| JetBrains Plugin Verifier, both versions | `d97a16fb` | compatible |
| JetBrains package, installed in a real IDEA 2026.1 | `d97a16fb` | loads, colours, live error, server starts and ends |
| Demo of the handover with the packaged program | `d97a16fb` | works, and an edited generated file is kept |
| npm package, installed from a mirror, path with a space and an accent | `0016806a` | server starts through npm's `veld.cmd`, ends, no process left |

The failure is `validate_false_skips_runtime_validation_per_version` of the Node generator. Its script
ends with `process.exit(0)` after a `fetch`, and Node 24.14 on Windows crashes there: 40 of 40 times
also without any Veld code. CI has Node 22.

52 of the 4,172 tests say that they skip themselves, because something is not installed here: Kotlin
(15), Swift (14), an SMT solver (10), Kafka and RabbitMQ (8), PostgreSQL and Go (3), and the right to
create links (2). CI has these
except the two brokers, which nobody runs yet: it needs `VELD_KAFKA` and `VELD_RABBITMQ`.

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
