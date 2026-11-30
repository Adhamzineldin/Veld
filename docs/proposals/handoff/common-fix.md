# Rules for the fix phase (from 29 Nov 2026)

Every feature is built. The owner's rule was: build everything, then run the whole suite once, then **fix until nothing fails**. This is the fixing. These rules **replace section 1 of `common.md`**; its sections 2 to 4 still hold (machine, house rules, report).

## You may run tests now, in your scope

- Run the tests of the crate or crates your start message names, with the environment line it gives. Run a single test or a single test file while you work on it (`cargo test -p <crate> --test <file> -- <name>`), and the whole crate once at the end. Do not run other crates' suites.
- Toolchain tests need their tools: the environment line puts `javac`, `mvn` and `z3` on the path and sets `VELD_REQUIRE_TOOLCHAINS=1`, so a missing tool is a failure, not a skip. A test that prints that it skipped is not passing: say so.
- Broker tests (`VELD_KAFKA`, `VELD_RABBITMQ`) are not in scope unless the start message says so.

## What is wrong when a test fails: the order of the arbiters

These tests were written without ever being run, by agents reading the code. **A failing test is as likely to be a wrong test as wrong code.** Decide in this order, and say in your report which it was for every failure you fixed:

1. **The spec** (`spec/*.md`) says what holds. Where code and spec disagree, the code is wrong, unless the spec contradicts itself or another spec: then stop on that one and report it.
2. **The reference evaluator** (`crates/veld-rules`) and **the goldens** (`tests/wire/`, `tests/rules/`) are what the generators are held to. A golden whose values were simulated by hand (the README or the commit says so) can itself be wrong: check it against the reference first, and fix the golden only when the reference and the spec agree against it.
3. **A generator** that disagrees with the reference is wrong.
4. **A test assertion** that contradicts the spec, the reference or the golden is wrong: fix the assertion and give the reason in one line.
- **The cross-target rule:** when the same case passes in two targets and fails in the third, fix the third target's code, not the case.
- **Never weaken a test to make it pass.** Loosening an assertion, adding a skip, deleting a case or raising a timeout is allowed only with a one-line reason that names the spec section or the golden, and every one goes in your report. A test that is slow or flaky (timers, ports): run it alone and single-threaded (`-- --test-threads=1`) before you call it a bug.

## Snapshots

- The environment line sets `INSTA_UPDATE=unseen`: new snapshots are written as `.snap.new` / pending files and do not fail the run. **Do not accept them** and do not run `cargo insta accept`. Read the ones of the tests you fixed and say in your report if one looks wrong.
- A test that fails because an **existing** snapshot changed: read the difference. If it is exactly what the work intended, list it (file and one line why) and leave it; the main session updates it. If it is not, it is a bug: fix the code.

## Commits

- One fix per commit, as small as possible, message `fix(<area>): <what was wrong>` or `test(<area>): <what the assertion got wrong>`, ending with the single line `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`. Commit after each fix: a usage limit or a dropped connection can stop you at any time.

## Your report

1. Per crate: the totals before and after (passed, failed, ignored), and the command that produced them.
2. Every failure you fixed, one line each: the test, what was wrong (code, test, golden, spec), the commit.
3. Every failure you did not fix, with the first lines of its output and what you think it is.
4. Every test edit that changed what is asserted, with its reason.
5. Snapshots: how many new ones the run wrote, and any changed existing snapshot with one line why.
