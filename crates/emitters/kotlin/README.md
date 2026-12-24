# veld-emit-kotlin

The `kotlin` generator: a typed client for Android and the JVM (role `client` only). What it writes
is specified in `spec/targets/mobile.md` and `spec/targets/kotlin.md`; this page is for working on it.

| Path | What it is |
|---|---|
| `src/lib.rs` | options, capabilities, the order of the files |
| `src/tree.rs` | which declarations are generated, packages, imports of a file |
| `src/types.rs`, `src/names.rs` | types, codecs and schemas; identifiers, literals, KDoc |
| `src/models.rs` | models, enums, unions, errors, state machines |
| `src/client.rs`, `src/policies.rs` | the client of a service, `can<Endpoint>`; policy functions |
| `src/rules.rs`, `src/expr.rs` | invariants and derived fields; expressions through `veld_codegen::expr` |
| `src/messages.rs` | message catalogs |
| `src/readme.rs`, `src/examples.rs` | the `README.md` of the output; its calls, written from the contract |
| `src/runtime.rs`, `runtime/*.kt` | the runtime, real Kotlin files with `// #if` regions |
| `src/clashes.rs` | names that Kotlin cannot tell apart (`E0801`) |

## Tests

```bash
cargo test -p veld-emit-kotlin
```

`tests/toolchain.rs` needs a Kotlin 2 compiler (`VELD_KOTLINC`: the script or the folder with
`bin/kotlinc`; else `kotlinc` on PATH), `java` and, for the servers, `npm ci` in
`tests/toolchain/ts`. Without them its tests are skipped with a message;
`VELD_REQUIRE_TOOLCHAINS=1` makes that a failure. The first run fetches OkHttp, Okio and `kotlinx-coroutines` (for one test) from Maven
Central into `tests/toolchain/kotlin/.jars` and checks their SHA-256.

The compiler runs three times: twice at the same time, over half of the clients of every contract of
the repository each (strict, warnings as errors), and once over the programs in
`tests/toolchain/kotlin`. That takes minutes, so the jars stay in `tests/toolchain/kotlin/.work` and
are used again until a source changes. A generated file
that fails to compile is in `.work/generated_a` or `_b`.

Variables choose where the programs run and how old it is, which CI does in jobs of their own:

| Variable | Meaning |
|---|---|
| `VELD_OKHTTP=4` | the oldest OkHttp instead of the newest; its jars are in `.work/okhttp4` |
| `VELD_KOTLIN_JAVA` | the `java` that runs the programs, such as one of Java 8. The compiler keeps using the one on PATH |
| `VELD_ANDROID`, `VELD_ANDROID_SDK` | the serial number of a device or emulator (`emulator-5554`) and the folder of the Android SDK: the programs run there instead, started by `app_process`. Leave out `a_java_program_calls_the_client`, which compiles while it runs |
