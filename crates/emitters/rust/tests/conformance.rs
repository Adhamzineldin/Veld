//! The shared checks every generator must pass: capability coverage, signatures, determinism.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_emit_conformance::{FIXTURES, check_generator, check_signatures, compile};
use veld_emit_rust::Rust;

#[test]
fn passes_the_shared_conformance_suite() {
    check_generator(&Rust);
}

/// Every `sig` in the IR (declarations and operations) must appear verbatim in the output.
#[test]
fn every_generated_sig_equals_the_ir_sig() {
    let plain = FIXTURES.iter().find(|f| f.feature.is_none()).unwrap();
    let ir = compile(plain.name, plain.source);
    let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    for role in Rust.roles() {
        let req = GenRequest {
            ir: &ir,
            role: *role,
            services: services.clone(),
            consumes: vec![],
            framework: None,
        };
        let files = Rust
            .generate_dyn(
                &req,
                &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
            )
            .unwrap();
        check_signatures(&ir, &services, &files).unwrap();
    }
}

#[test]
fn output_is_deterministic() {
    let plain = FIXTURES.iter().find(|f| f.feature.is_none()).unwrap();
    let ir = compile(plain.name, plain.source);
    let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    let req = GenRequest {
        ir: &ir,
        role: Rust.roles()[0],
        services,
        consumes: vec![],
        framework: None,
    };
    let a = Rust
        .generate_dyn(
            &req,
            &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
        )
        .unwrap();
    let b = Rust
        .generate_dyn(
            &req,
            &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
        )
        .unwrap();
    assert_eq!(a, b);
}

#[test]
fn a_capability_that_is_not_declared_is_reported_not_silently_ignored() {
    for fixture in FIXTURES.iter().filter(|f| f.feature.is_some()) {
        let ir = compile(fixture.name, fixture.source);
        let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
        let role = Rust.roles()[0];
        let req = GenRequest {
            ir: &ir,
            role,
            services,
            consumes: vec![],
            framework: None,
        };
        let caps = Rust.capabilities(role);
        let feature = fixture.feature.unwrap();
        let reported = veld_codegen::check_capabilities(&ir, &req, &caps)
            .iter()
            .any(|d| d.code == "E0801");
        assert_eq!(reported, !caps.supports(feature), "{}", fixture.name);
    }
}

/// The `axum` server serves every feature, WebSocket included.
#[test]
fn the_axum_server_passes_the_conformance_kit_with_everything() {
    veld_emit_conformance::check_generator_with(
        &Rust,
        veld_emit_conformance::Setup {
            framework: Some("axum"),
            rejected: &[],
        },
    );
}

fn client_request<'a>(ir: &'a veld_ir::Ir, framework: Option<&str>) -> GenRequest<'a> {
    GenRequest {
        ir,
        role: Role::Client,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: framework.map(str::to_string),
    }
}

/// The blocking `ureq` transport has no WebSocket client: a contract with `ws` endpoints is
/// `E0801`, and every other fixture generates.
#[test]
fn the_ureq_client_rejects_websockets_with_e0801_and_serves_the_rest() {
    for fixture in FIXTURES {
        let ir = compile(fixture.name, fixture.source);
        let req = client_request(&ir, Some("ureq"));
        let uses_ws = ir
            .features_used(&req.services)
            .contains(&veld_ir::Feature::StreamingWs);
        match Rust.generate_dyn(
            &req,
            &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
        ) {
            Ok(files) => {
                assert!(!uses_ws, "{}: a ws contract must be refused", fixture.name);
                check_signatures(&ir, &req.services, &files).unwrap();
            }
            Err(d) => {
                assert!(uses_ws, "{}: unexpected failure {d:?}", fixture.name);
                assert!(d.iter().all(|d| d.code == "E0801"), "{d:?}");
            }
        }
    }
}

#[test]
fn unknown_frameworks_and_options_are_reported() {
    let plain = FIXTURES.iter().find(|f| f.feature.is_none()).unwrap();
    let ir = compile(plain.name, plain.source);
    let mut req = client_request(&ir, Some("hyper"));
    let err = Rust
        .generate_dyn(
            &req,
            &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
        )
        .unwrap_err();
    assert_eq!(err[0].code, "E0803");
    assert!(
        err[0].message.contains("reqwest, ureq"),
        "{}",
        err[0].message
    );
    req.framework = None;
    let err = Rust
        .generate_dyn(
            &req,
            &veld_codegen::with_target_name(&serde_json::json!({ "bogus": true }), "t"),
        )
        .unwrap_err();
    assert_eq!(err[0].code, "E0802");
    let err = Rust
        .generate_dyn(
            &req,
            &veld_codegen::with_target_name(&serde_json::json!({ "crate-name": "1 bad" }), "t"),
        )
        .unwrap_err();
    assert_eq!(err[0].code, "E0802");
    // A server takes `axum` only, and no `actix`.
    let server = GenRequest {
        role: Role::Server,
        framework: Some("actix".into()),
        ..client_request(&ir, None)
    };
    let err = Rust
        .generate_dyn(
            &server,
            &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
        )
        .unwrap_err();
    assert_eq!(err[0].code, "E0803");
    assert!(err[0].message.contains("axum"), "{}", err[0].message);
}

/// A crate with a rule carries no unresolved region marker.
#[test]
fn a_crate_with_a_rule_has_no_gate_markers() {
    let ir = veld_emit_conformance::ir_with_rule();
    for role in Rust.roles() {
        let req = GenRequest {
            ir: &ir,
            role: *role,
            services: ir.services.iter().map(|s| s.id).collect(),
            consumes: vec![],
            framework: None,
        };
        let files = Rust
            .generate_dyn(
                &req,
                &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
            )
            .unwrap();
        assert!(files.contains("src/veld/rules/mod.rs"));
        for (path, bytes) in files.iter() {
            let text = String::from_utf8_lossy(bytes);
            assert!(
                !text.contains("// #if") && !text.contains("// #endif"),
                "{path}"
            );
        }
    }
}

/// Every contract of the kit that uses a rules feature: a hand-built invariant and block, and the
/// ones the compiler made for endpoint rules, a state machine, a transition, a policy, a read of
/// the principal and a policy that no endpoint uses.
fn rules_contracts() -> Vec<veld_ir::Ir> {
    vec![
        veld_emit_conformance::ir_with_rule(),
        veld_emit_conformance::ir_with_endpoint_rules(),
        veld_emit_conformance::compiled_endpoint_rules_contract(),
        veld_emit_conformance::compiled_state_machine_contract().0,
        veld_emit_conformance::compiled_transition_contract().0,
        veld_emit_conformance::compiled_policy_contract().0,
        veld_emit_conformance::compiled_principal_read_contract().0,
        veld_emit_conformance::compiled_unused_policy_contract(),
    ]
}

/// Invariants, endpoint rules, state machines and policies are all enforced, in both roles, with a
/// hand-built and a compiled contract: the capabilities declare them, the gate lets them through,
/// generation succeeds, every signature is embedded and no region marker is left in the output.
/// (This is the local, stricter form of the shared `check_*_supported` helpers, which still hold
/// the other generators to refusing the last two.)
#[test]
fn rust_enforces_every_rules_feature() {
    use veld_codegen::check_capabilities;
    for role in Rust.roles() {
        let caps = Rust.capabilities(*role);
        for f in veld_ir::Feature::RULES {
            assert!(
                caps.supports(f),
                "{}: `{}` is not declared",
                role.name(),
                f.name()
            );
        }
        for ir in rules_contracts() {
            let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
            let req = GenRequest {
                ir: &ir,
                role: *role,
                services: services.clone(),
                consumes: vec![],
                framework: None,
            };
            let gate = check_capabilities(&ir, &req, &caps);
            assert!(
                gate.is_empty(),
                "{}: the gate reported {gate:?}",
                role.name()
            );
            let files = match Rust.generate_dyn(
                &req,
                &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
            ) {
                Ok(files) => files,
                Err(d) => panic!("{}: generate failed: {d:?}", role.name()),
            };
            check_signatures(&ir, &services, &files).unwrap();
            for (path, bytes) in files.iter() {
                let text = String::from_utf8_lossy(bytes);
                assert!(
                    !text.contains("// #if") && !text.contains("// #endif"),
                    "{path}"
                );
            }
        }
    }
}

/// A crate with endpoint rules carries no unresolved region marker either.
#[test]
fn a_crate_with_endpoint_rules_has_no_gate_markers() {
    for ir in [
        veld_emit_conformance::ir_with_endpoint_rules(),
        veld_emit_conformance::compiled_endpoint_rules_contract(),
    ] {
        for role in Rust.roles() {
            let req = GenRequest {
                ir: &ir,
                role: *role,
                services: ir.services.iter().map(|s| s.id).collect(),
                consumes: vec![],
                framework: None,
            };
            let files = Rust
                .generate_dyn(
                    &req,
                    &veld_codegen::with_target_name(&serde_json::Value::Null, "t"),
                )
                .unwrap();
            for (path, bytes) in files.iter() {
                let text = String::from_utf8_lossy(bytes);
                assert!(
                    !text.contains("// #if") && !text.contains("// #endif"),
                    "{path}"
                );
            }
        }
    }
}

/// Events (`spec/events.md`): the server declares `events` and generates a service that publishes
/// or subscribes, and the client generates the same files with and without events.
#[test]
fn rust_server_generates_events_and_the_client_ignores_them() {
    veld_emit_conformance::check_events_are_generated(&Rust).unwrap();
    veld_emit_conformance::check_events_are_ignored_by_clients(&Rust).unwrap();
}

/// `@retry`, `@deadLetter` and `@ordered` (`spec/events.md` section 10.8): the Rust server
/// declares `events_delivery` and generates a service that uses one; the client keeps its bytes.
#[test]
fn rust_server_generates_channel_annotations_and_the_client_ignores_them() {
    veld_emit_conformance::check_events_delivery_is_generated(&Rust).unwrap();
    veld_emit_conformance::check_events_delivery_is_ignored_by_clients(&Rust).unwrap();
}

/// `@rollout(audit)` (`spec/rules.md` section 17.1): Rust declares `rules_rollout` as a server and
/// as a client, so an audited invariant, `require` and `ensure` pass the gate and generate.
#[test]
fn rust_generates_audited_rules() {
    veld_emit_conformance::check_rollout_is_generated(&Rust).unwrap();
}

/// Derived fields (`spec/rules.md` section 17.2): a body, a fact and an error with a derived
/// field are generated, in the roles that see them.
#[test]
fn rust_generates_derived_fields() {
    veld_emit_conformance::check_derived_is_generated(&Rust).unwrap();
}

/// The shared checks hold a generator that does not support state machines and policies to
/// `E0801`. Rust supports them, so both checks must now notice that it does.
#[test]
fn rust_supports_state_machines_and_policies_so_the_refusal_checks_fail() {
    let sm = veld_emit_conformance::check_state_machines_are_refused(&Rust);
    assert!(
        sm.is_err_and(|e| e.contains("declares `rules_transitions`")),
        "Rust must declare `rules_transitions`"
    );
    let pol = veld_emit_conformance::check_policies_are_refused(&Rust);
    assert!(
        pol.is_err_and(|e| e.contains("declares `rules_policies`")),
        "Rust must declare `rules_policies`"
    );
}

/// `@version` and `@idempotent` (`spec/rules.md` sections 11.7 to 11.12): the Rust generator
/// declares both features in every role and generates the contracts that use them.
#[test]
fn rust_generates_version_and_idempotency() {
    veld_emit_conformance::check_version_is_generated(&Rust).unwrap();
    veld_emit_conformance::check_idempotency_is_generated(&Rust).unwrap();
}

/// Sagas (`spec/platform.md` sections 17 and 18): the Rust server declares `sagas` and generates a
/// contract with a `saga post` endpoint only with the target option `sagas = "experimental"`; the
/// client needs nothing new and generates it either way.
#[test]
fn rust_generates_sagas() {
    let mut options = veld_emit_conformance::options();
    options["sagas"] = serde_json::json!("experimental");
    veld_emit_conformance::check_sagas_are_generated_with(&Rust, &options).unwrap();
}

/// Without the option a server is refused with `E0801`, one diagnostic at the saga endpoint, and
/// the message names the option. A client is not refused.
#[test]
fn rust_refuses_a_saga_without_the_option_and_names_it() {
    for (ir, line) in veld_emit_conformance::compiled_saga_contracts() {
        let req = GenRequest {
            ir: &ir,
            role: Role::Server,
            services: ir.services.iter().map(|s| s.id).collect(),
            consumes: vec![],
            framework: None,
        };
        let err = Rust
            .generate_dyn(&req, &veld_emit_conformance::options())
            .unwrap_err();
        assert_eq!(err.len(), 1, "{err:?}");
        assert_eq!(err[0].code, "E0801");
        assert!(
            err[0].message.contains("sagas = \"experimental\""),
            "{}",
            err[0].message
        );
        assert_eq!(err[0].origin.as_ref().map(|o| o.line), Some(line));
        let client = GenRequest {
            role: Role::Client,
            ..req
        };
        assert!(
            Rust.generate_dyn(&client, &veld_emit_conformance::options())
                .is_ok()
        );
    }
}

#[test]
fn rust_generates_timed_moves() {
    veld_emit_conformance::check_timed_is_generated(&Rust).unwrap();
}

#[test]
fn rust_generates_flags() {
    veld_emit_conformance::check_flags_are_generated(&Rust).unwrap();
}

#[test]
fn rust_generates_deadlines_and_service_levels() {
    veld_emit_conformance::check_timeouts_are_generated(&Rust).unwrap();
    veld_emit_conformance::check_slo_is_generated(&Rust).unwrap();
}

/// `visibility` is opt-in (`spec/platform.md` section 2): the Rust server declares it and
/// generates a contract with a `@visible` field (also on a declared error); the Rust client is not
/// asked.
#[test]
fn rust_generates_visibility_as_a_server() {
    veld_emit_conformance::check_visibility_is_generated(&Rust).unwrap();
}

/// `tenancy` is opt-in (`spec/platform.md` section 3): Rust declares it as a server and as a
/// client, and generates a tenant-scoped model, a tenant-scoped fact and an event with a tenant.
#[test]
fn rust_generates_tenancy() {
    veld_emit_conformance::check_tenancy_is_generated(&Rust).unwrap();
}

/// `audit` is opt-in (`spec/platform.md` section 4): the Rust server declares it and generates an
/// audited endpoint and an audited service; an audited `ws` endpoint is still `E0801`, at the
/// endpoint.
#[test]
fn rust_generates_audit_as_a_server() {
    veld_emit_conformance::check_audit_is_generated(&Rust).unwrap();
    veld_emit_conformance::check_audited_ws_is_refused(&Rust).unwrap();
}

/// `limits` is opt-in (`spec/platform.md` section 5): Rust declares it as a server and as a
/// client (which waits and sends again) and generates an endpoint with `@limit`.
#[test]
fn rust_generates_limits() {
    veld_emit_conformance::check_limits_are_generated(&Rust).unwrap();
}

/// Message catalogs (`spec/platform.md` section 22): the Rust server and client both declare
/// `messages` and generate a member that has catalogs.
#[test]
fn rust_generates_message_catalogs() {
    veld_emit_conformance::check_messages_are_generated(&Rust).unwrap();
}

/// Retention (`spec/platform.md` section 23): the Rust server declares `retention` and generates a
/// contract with `@retain` models; its client, which has nothing to generate for it, is not affected.
#[test]
fn rust_generates_retention_in_the_server_only() {
    veld_emit_conformance::check_retention_is_generated(&Rust).unwrap();
}

/// `emits` and the outbox (`spec/events.md` section 11): the Rust server declares `events_outbox` and
/// generates a service with an emitting `transition`; the client keeps its bytes.
#[test]
fn rust_server_generates_the_outbox_and_the_client_ignores_it() {
    veld_emit_conformance::check_events_outbox_is_generated(&Rust).unwrap();
    veld_emit_conformance::check_events_outbox_is_ignored_by_clients(&Rust).unwrap();
}

/// A declaration called like a type the generator emits itself generates in Rust
/// (`spec/targets/rust.md`, "Names that clash"): the types of a service live in a module of their
/// own and refer to the contract's types by their full path, so the two never meet.
#[test]
fn rust_generates_a_declaration_called_like_a_type_it_emits() {
    use veld_emit_conformance::{Clash, KINDS, check_name_clash};
    for kind in KINDS {
        for role in Rust.roles() {
            for name in [
                "HoldRequest",
                "RoomsService",
                "RoomsHooks",
                "RoomsHandler",
                "RoomsClient",
            ] {
                check_name_clash(&Rust, *role, (kind, name), Clash::Generated).unwrap();
            }
        }
    }
}
