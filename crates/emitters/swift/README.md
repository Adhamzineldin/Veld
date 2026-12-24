# veld-emit-swift

The `swift` generator: a client package for iOS, macOS, Linux and Windows.

- What the output looks like and what it cannot do: `spec/targets/swift.md`.
- What every mobile client does: `spec/targets/mobile.md`.
- How generators work: `docs/emitter-guide.md`.

## Where things are

| Path | What it holds |
|---|---|
| `src/tree.rs`, `src/names.rs`, `src/types.rs` | names, reserved words, clashes, and how a type is written |
| `src/models.rs`, `src/machine.rs`, `src/rules.rs` | the declarations, state machines and rule sets |
| `src/client.rs` | one client per service |
| `src/policy.rs`, `src/expr.rs`, `src/messages.rs` | policies, `can...`, expressions and catalogs |
| `src/package.rs` | the files around them |
| `src/readme.rs`, `src/examples.rs` | the `README.md` of the output; its calls, written from the contract |
| `runtime/` | the Swift runtime, embedded byte for byte by `src/runtime.rs` |

A new file in `runtime/` must be added to `FILES` in `src/runtime.rs`, and a new public type there to
the names a contract cannot hide; unit tests check both.

## Tests

```bash
cargo test -p veld-emit-swift
```

`tests/toolchain.rs` builds the generated packages with the real compiler and runs
`tests/toolchain/swift/Checks` against the Node servers of `tests/toolchain/ts` (`npm ci` there
first). The compiler is `VELD_SWIFT`, or `swift` on `PATH`. Without it those tests are skipped with a
message; with `VELD_REQUIRE_TOOLCHAINS=1` they fail. On a Mac, `VELD_IOS_SIMULATOR=booted` builds the
program for iOS 15 and runs it in the simulator that is started.
