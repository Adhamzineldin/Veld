# Failures of the CLI, parity and xtask suites (run at 98dad491, 29 Nov)

`veld` 351 passed / 12 failed; `veld-wasm` 11 / 1; `xtask` 18 / 1. Logs: `~/veld-work/run1/{veld,veld-wasm,xtask}.log`.

- `conditional_cli.rs` and `derived_cli.rs` (`a_generator_that_does_not_implement_…_refuses_with_e0801`, 3 tests): the default generators now implement the features: the tests must say they generate.
- `examples.rs`: `committed_output_of_every_example_is_up_to_date`, `generating_twice_from_scratch_gives_the_committed_bytes`; `examples_e2e.rs`: `hello_server_and_react_app_run`, `bookings_server_enforces_the_contract_rules`, `library_package_services_share_types_and_errors`, `microservices_run_together_across_node_and_java`; `setup_cli.rs`: `init_generate_setup_then_tsc_resolves_the_generated_packages`. The committed `examples/**/generated` trees are stale (runtime config, P4 messages, the owner's 27 Nov fixes edited generated files by hand, so `veld generate` refuses: "1 generated file(s) … were edited since Veld wrote them"). Regenerate every example with `--force` once all emitter fixes are in, read the diff, update the hand-written code that builds clients and handlers.
- `publish_add_check_generate_and_tamper_against_the_real_registry`, `transitive_dependencies_against_the_real_registry`: need a running registry; CI skips `_against_the_real_registry`. Not a failure to fix here.
- `veld-wasm` `event_tests::a_server_refuses_events_and_a_client_ignores_them`: servers generate events now; the test must say so.
- `xtask` `every_code_in_the_sources_is_documented`: it finds `E0046` in `crates/emitters/rust/tests/events_outbox.rs`, which is a rustc error code (a missing trait item), not a Veld code: exclude rustc's codes from the scan or phrase that test without the code.
