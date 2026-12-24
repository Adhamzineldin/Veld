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
| 11 Integration and review | pending | |

## Now

- [ ] Run the Java, Rust, CLI and xtask suites again in a path without spaces, with the network on
- [ ] Install the npm package for real, from a local mirror, and start the server through it
- [ ] Rebuild the candidate at the final commit; install both packages in real editors
- [ ] Release smoke report and notes for the documentation owner
- [ ] Pull request summaries and the final engineering report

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
| one Spring test | read a file of the Maven cache while another process downloaded it | this run |

The proof is the run in a path without spaces, under "Now".
