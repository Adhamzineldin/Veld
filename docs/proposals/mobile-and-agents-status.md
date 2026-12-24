# Mobile clients, AI and MCP: status and evidence

The work of "Mohamed: Mobile Emitters, AI & MCP" in the final plan, as of 24 December 2026. Each item names the document that says how it behaves and the test that shows it. Run a test by its name: `cargo test -p <crate> --test <file> <name>`.

## Phase 1: foundation

| Plan item | Where |
|---|---|
| Kotlin and Swift emitter specifications | [`kotlin.md`](../../spec/targets/kotlin.md), [`swift.md`](../../spec/targets/swift.md) |
| Capability matrix | [`mobile.md`](../../spec/targets/mobile.md) section 2; `capabilities.rs` of each emitter holds the code to it |
| Development environments and toolchains | the Kotlin and Swift jobs of [`ci.yml`](../../.github/workflows/ci.yml) |
| Project scaffolding | `crates/emitters/kotlin`, `crates/emitters/swift` |
| A1 JSON diagnostics schema | [`agent-cli.md`](../../spec/agent-cli.md) |

## Phase 2: implementation

| Plan item | Evidence |
|---|---|
| Kotlin models, errors, HTTP, first round trip | `veld-emit-kotlin`, `toolchain`: `every_contract_compiles_without_a_warning`, `round_trip_against_the_node_server`, `requests_failures_and_deadlines` |
| Kotlin SSE and WebSocket | `server_sent_events`, `web_sockets` (WebSocket needs the `okhttp` framework) |
| Swift models, errors, HTTP | `veld-emit-swift`, `toolchain`: `calls_the_node_server`, `covers_the_platform_features`, `builds_requests` |
| Swift SSE and WebSocket | `streams_from_the_node_server`, `talks_over_websockets`, `connects_again_after_a_drop` |
| Swift rule helpers, offline rules and states | `works_offline`; the same for Kotlin in `rules_policies_states_and_messages_offline` |
| A1: JSON diagnostics, fix-its, context, guard, pull request summary | `veld`, `agent_cli` |
| A2: `check --impl`, `--stubs`, the skill | [`agent-cli.md`](../../spec/agent-cli.md), [the guide](../guides/agents.md) |
| `check --impl` with Maven and Gradle | `veld`, `impl_cli`: `a_java_server_with_a_maven_build`, `a_java_server_with_a_gradle_build` |
| Impact with the registry | `veld`, `registry_e2e`: `publishing_depending_and_impact_against_the_real_registry` (the real registry and PostgreSQL) |
| Thin MCP (`veld mcp`) | `veld`, `mcp_cli` |
| Product tools and their auth (`veld export mcp`) | [`mcp.md`](../../spec/mcp.md); `veld-tools`, `mcp` |

## Phase 3: verification

| Plan item | Result |
|---|---|
| Compilation of both clients | Kotlin: no warning, API of Java 8. Swift: warnings are errors, Swift 6 language mode, on macOS, Linux and Windows |
| Round trips of both clients | against the generated Node server, in the tests of phase 2 |
| Kotlin on Android | the programs of the toolchain tests in emulators with Android 8.0 (API 26) and Android 15 (API 35): 14 of 14 on each. The caller written in Java runs on the JVM only |
| Swift on iOS | the program of the toolchain tests, built for iOS 15, passes in the iOS simulator in CI. The simulator has the iOS version of the CI machine, not iOS 15 |
| Cancelling early | the emulator with Android 8.0 showed that a Kotlin stream or channel cancelled while it was being created could crash the app. That is fixed; `Cleanup.kt` in the toolchain tests cancels one before it begins |
| Oldest versions | Kotlin 2.0 with Java 8 and OkHttp 4: 15 of 15. Swift 5.9 on Linux, where Foundation has no WebSockets: they answer with a typed error there |
| Rule vectors | of the 169 cases in `tests/rules/core`, Kotlin passes 166 and Swift 167. Two test an output mode only a server has. One more gives Kotlin a malformed value that its types cannot hold |
| Offline | rules, policies, state moves and messages answer without a network |
| Agent loop | an agent that had only the contract, the stubs and the skill implemented the bookings server in one round of code: `check --impl` complete, 38 of 38 examples in `veld test`, 38 of 38 against the running server, and `veld guard` found no generated file edited. This was run by hand once, on 23 December 2026; it is not a test in CI |
| Exported MCP | `veld`, `examples_e2e`: `bookings_server_enforces_the_contract_rules` starts the server and lets an agent book and pay through the MCP tools ([`agent.ts`](../../examples/bookings/web/test/agent.ts)) |
| Demo for a meeting | [`examples/bookings/demo`](../../examples/bookings/demo/README.md), which `examples_e2e` runs. Its agents are scripted |
| MCP auth and rules | the same test: `Unauthorized`, `Forbidden`, `ValidationError`, `RoomFull`, `RoomClosed` and `InvalidTransition` reach the agent exactly as they reach the web app |
| CI | all 18 jobs pass at commit `d2eae89c` ([run](https://github.com/Adhamzineldin/Veld/actions/runs/51500980204)): the tests on Linux, macOS and Windows, both clients, Android, the iOS simulator, the registry and the Java adapters |

## What has not been shown

- Neither client has run on a real phone, or inside an app: the main thread, the life cycle of a screen, R8 and the App Store are not part of any test.
- The staging registry has not been used. The test for it is ready and needs its address and a token ([how](../../registry/README.md#against-a-running-registry)).
- A package name with a `-` or a `.` can be published, and no contract can import it: `use @org/my-package:...` is a syntax error. The registry and the language have to agree on one rule.
- The limits of Swift per platform are section 7 of [`swift.md`](../../spec/targets/swift.md). The one that matters on a phone: a stream that the server closes in an orderly way ends without an error.
- The review by the team is not finished. The snapshots of the generated Kotlin and Swift code were approved by Mohamed Elkot on 24 December 2026.
- The desktop guide of section 15 of [the proposal](rules-and-events.md) is not written. It is not in the final plan.
