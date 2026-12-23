# veld-emit-kotlin

The `kotlin` generator (role client). Scaffolded by `cargo xtask new-emitter kotlin`.

Read `docs/emitter-guide.md` first: it explains the generator contract, signatures and the
test suites. This file is your checklist.

## Where things stand

`capabilities()` is **empty**, so every contract that uses a feature reports `E0801`, and
`generate` writes one placeholder file per declaration. The shared conformance test
(`tests/conformance.rs`) passes already. It must keep passing at every step.

## Checklist

Work top to bottom. Do not skip a step, and flip **one capability at a time**.

1. [ ] **Types.** Map every `Scalar` to a native type (`veld_ir::Scalar::ALL`), and `List`, `Map`
   and `Decl` references. Put the mapping in one module (`types.rs`) with unit tests.
2. [ ] **Models.** Emit `model`, `enum` and `error` declarations. Use `veld_codegen::naming` for
   identifiers (casing and reserved words). Embed `decl.sig` **verbatim** in each declaration
   (a comment or a constant). Never compute a signature yourself.
3. [ ] **Validation.** Generate checks for `constraints` (`@min`, `@max`, `@length`, `@pattern`,
   `@format`). Then declare `Feature::Constraints`.
4. [ ] **Client** (role `client`). One method per endpoint: path, query, header and body binding,
   typed errors from `ep.errors`, the success status and type. Embed `ep.sig` verbatim.
5. [ ] **Server** (role `server`). One handler or interface per endpoint, plus the router
   adapter for each framework you list in `frameworks()`.
6. [ ] **Toolchain round trip.** Compile the generated code with the language's real compiler, and
   run it against a generated peer (for example: your client against the `node` server). Skip
   the test with a message when the toolchain is missing, but fail when
   `VELD_REQUIRE_TOOLCHAINS=1` is set.
7. [ ] **Snapshots.** Add `insta` snapshots of the generated tree for the fixtures in
   `veld-emit-conformance`. Review every snapshot by hand.

## Flipping a capability

For each `Feature` (`veld_ir::Feature::ALL`):

1. Implement the output for it.
2. Add it to `capabilities()`.
3. Run `cargo test -p veld-emit-kotlin`. The conformance suite now generates the matching
   fixture and checks its signatures and determinism.
4. Add a snapshot and a toolchain round trip for it.

Never declare a capability you did not implement: the host would then emit wrong code instead
of `E0801`.

## Definition of done

- [ ] `cargo test -p veld-emit-kotlin` is green, with `VELD_REQUIRE_TOOLCHAINS=1`.
- [ ] `cargo clippy -p veld-emit-kotlin --all-targets -- -D warnings` is clean, and the crate has
  no `unwrap`, `expect` or `panic` outside tests.
- [ ] Every capability you declare has a snapshot and a toolchain round trip.
- [ ] Every other feature is reported as `E0801` by `veld generate` (try it on a contract that
  uses it).
- [ ] The generated code has zero runtime dependencies, apart from the framework the user chose.
- [ ] Output is deterministic: no timestamps, absolute paths or host names; sorted iteration.
- [ ] Generated files never import anything the user must install for type-only use.
- [ ] A `spec/targets/kotlin.md` page describes the type mapping, options and frameworks.
