# Pull requests: the editor work of Veld 2

Texts for the pull requests of `magdy/ide-v2-finish`, and what each reviewer should look at. No
request is open yet. The commits are in this order on one branch, so there are two ways:

- **One request** with the text of "All of it". The commits can be read one by one.
- **A stack of six.** Each branch ends at the last commit of its row and has the one before as its
  base. The requests are merged from the first to the last.

| # | Last commit | Size | Reviewer |
|---|---|---|---|
| 1 | `7464fa88` | 17 files, +2043 −166 | Adham |
| 2 | `b9db2711` | 27 files, +1693 −317 | Adham |
| 3 | `22263e5b` | 17 files, +1689 −100 | Adham, Mohamed |
| 4 | `2904248d` | 10 files, +2566 −275 (most of it is `package-lock.json`) | Adham |
| 5 | `eac0d40c` | 15 files, +758 −439 | Shahd |
| 6 | the end of the branch | 37 files, about +2200 −300 with these documents | Adham |

`master` is 15 commits ahead of the base (`bbe3e0ea`, 2026-12-24). A trial merge has no conflict; the
only file that both sides change is `.github/workflows/ci.yml`. The tracker has the test run of the
merge.

`ci.yml` runs for pull requests to `master` and by hand. For requests 2 to 6 of a stack, whose base
is another branch, it has to be started by hand.

## All of it

> **Editor support for Veld 2: safe rename, live checks, and plugins that can be installed**
>
> The language server, the VS Code extension and the JetBrains plugin are brought to version 2.
>
> - Rename and references cover the whole language: rules, examples, events, sagas and paths. A
>   rename is compiled before it is offered, and refused with the reason if it would break or change
>   something.
> - The editor reports what `veld check` reports, while typing. Every project of a window is served.
> - Both plugins find the program behind an npm installation, start it without a shell, and start
>   nothing for a project that is not trusted.
> - CI installs the packages in the oldest and newest supported editors. A release builds both
>   plugins, with checksums. Nothing is sent to a marketplace.
>
> No change of the language, of the generated code or of the command line's output.
>
> **How to check it:** `docs/notes/magdy-ide-handover.md` has a demo of ten minutes, the smoke report
> and the known limits.

## 1. Safe rename and complete references

> A rename edited only the uses that the compiler records. In our fixtures and examples 85 of 220
> renames broke the contract, every parameter among them.
>
> References and rename now read one list of uses, with rules, examples, sagas, events, handlers and
> the `{id}` of a path. The result is compiled in memory first. The rename is refused if it adds an
> error, gives another name a new meaning, orphans a translation, or cannot be checked.
>
> **Tests:** a sweep renames every symbol of the fixtures and of four examples, compiles the result
> and compares what each name means.

Look at: `rename_guard.rs` (what is refused, and why), `uses.rs` (is a place missing?).

## 2. One way to find and start Veld

> The bare name in `veld.path` was started. On Windows this fails for npm, whose command is a script,
> and it prefers a `veld.exe` in the opened folder. Both plugins now resolve an absolute native
> program and start it without a shell.
>
> VS Code: commands save changed contracts first and can be cancelled, and starts and stops of the
> server wait for each other. JetBrains: a server that cannot start says why, a changed setting
> restarts it, and the Kotlin library is no longer in the package.
>
> **Tests:** real VS Code windows (`npm run test:host`), and IntelliJ 2024.3 and 2026.1.

Look at: `launch.ts` and `VeldExecutable.kt` must give the same answers.

## 3. The editor shows what `veld check` shows

> Lint findings, examples that cannot be completed, imports of indirect dependencies and message
> catalogs were visible only on the command line. Each `veld.toml` of a window is a project of its
> own now, and symbols are found in the whole workspace.
>
> A fix that is a guess is no longer marked as preferred, because editors apply those without asking.
>
> **Tests:** `apps/veld/tests/lsp_cli.rs` compares the server with `veld check --format json` on every
> example.

Look at: `projects.rs` (which project owns a file). Mohamed: the difference between safe and
suggested fixes, and the three errors that have no fix yet (`E0304`, `E0003`, `E0004`).

## 4. Locked dependencies, real editors in CI, packages with checksums

> The extension is built with `npm ci` from a lockfile. CI installs the package in the oldest and
> newest VS Code on three systems, and tests the JetBrains plugin in the oldest and newest IDE. A
> skipped test fails the job.
>
> `release.yml` builds both plugins from the commit of the release and adds them to `SHA256SUMS`. It
> sends nothing to a marketplace.

Look at: the permissions and the `needs` of `editor-plugins` in `release.yml`.
Before merging: start `release.yml` by hand with `dry-run`. It has not run on GitHub yet.

## 5. Colours and documentation

> The words of events, sagas, policies and examples were plain text in both editors, and in JetBrains
> so was everything that the server does not colour. The guides described version 0.1.0.
>
> **Tests:** one fails when the language gains a word without a colour, another reads the colours from
> the editor of the IDE.

Look at: the two READMEs, and whether the demo in the handover fits yours.

## 6. Fixes of the audit

> A second reader looked at the branch, and then at the fixes. All findings are in
> `docs/notes/magdy-ide-tracker.md`, with the commit of each fix. The ones that matter most:
>
> - A contract that several projects or packages read is kept up to date in all of them, and no name
>   in it is renamed.
> - A rename keeps the results of the examples.
> - Cancelling a command also stops what it started.
> - JetBrains starts nothing for a project that is not trusted.
> - While a `veld.toml` has a mistake, nothing is renamed that its project may read.
> - The release job that runs install scripts has no token that can write.

Look at: `places.rs`, `runner.ts`, `VeldTrust.kt`.

## Questions for the reviews

1. **Adham:** a beta has plugins with the version of the final release (`2.0.0`), so the marketplaces
   cannot take it. Is a file to download enough for betas?
2. **Adham:** `veld check` prints `shop/orders.veld` for `contracts/orders.veld`. The compiler's
   output was not in the scope of this branch. Do you want to change it?
3. **Mohamed:** may the compiler attach a fix to `E0304`, `E0003` and `E0004`? The editors show it as
   soon as it exists.
4. **Adham:** `tests/toolchain/ts/no_validate.ts` ends with `process.exit(0)`. With Node 24 on Windows
   this crashes after a `fetch`, also without Veld, so the test fails there. `process.exitCode = 0`
   does not. May that line be changed?
5. **Shahd:** does the demo cover what you need for the documentation?
