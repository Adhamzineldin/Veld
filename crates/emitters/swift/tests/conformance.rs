//! The shared checks every generator must pass: capability coverage, signatures, determinism.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use veld_codegen::{DynGenerator, GenRequest};
use veld_emit_conformance::{FIXTURES, check_generator, check_signatures, compile};
use veld_emit_swift::Swift;

#[test]
fn passes_the_shared_conformance_suite() {
    check_generator(&Swift);
}

/// Every `sig` in the IR (declarations and operations) must appear verbatim in the output.
#[test]
fn every_generated_sig_equals_the_ir_sig() {
    let plain = FIXTURES.iter().find(|f| f.feature.is_none()).unwrap();
    let ir = compile(plain.name, plain.source);
    let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
    for role in Swift.roles() {
        let req = GenRequest {
            ir: &ir,
            role: *role,
            services: services.clone(),
            consumes: vec![],
            framework: None,
        };
        let files = Swift.generate_dyn(&req, &serde_json::Value::Null).unwrap();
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
        role: Swift.roles()[0],
        services,
        consumes: vec![],
        framework: None,
    };
    let a = Swift.generate_dyn(&req, &serde_json::Value::Null).unwrap();
    let b = Swift.generate_dyn(&req, &serde_json::Value::Null).unwrap();
    assert_eq!(a, b);
}

#[test]
fn a_capability_that_is_not_declared_is_reported_not_silently_ignored() {
    for fixture in FIXTURES.iter().filter(|f| f.feature.is_some()) {
        let ir = compile(fixture.name, fixture.source);
        let services: Vec<_> = ir.services.iter().map(|s| s.id).collect();
        let role = Swift.roles()[0];
        let req = GenRequest {
            ir: &ir,
            role,
            services,
            consumes: vec![],
            framework: None,
        };
        let caps = Swift.capabilities(role);
        let feature = fixture.feature.unwrap();
        let reported = veld_codegen::check_capabilities(&ir, &req, &caps)
            .iter()
            .any(|d| d.code == "E0801");
        assert_eq!(reported, !caps.supports(feature), "{}", fixture.name);
    }
}

/// Every opt-in feature the client declares passes the gate and makes files.
#[test]
fn declared_features_are_generated() {
    use veld_emit_conformance as shared;
    type Check = fn(&dyn DynGenerator) -> Result<(), String>;
    let checks: [(&str, Check); 12] = [
        ("rollout", shared::check_rollout_is_generated),
        ("derived", shared::check_derived_is_generated),
        ("version", shared::check_version_is_generated),
        ("idempotency", shared::check_idempotency_is_generated),
        ("sagas", shared::check_sagas_are_generated),
        ("timed", shared::check_timed_is_generated),
        ("flags", shared::check_flags_are_generated),
        ("timeouts", shared::check_timeouts_are_generated),
        ("slo", shared::check_slo_is_generated),
        ("tenancy", shared::check_tenancy_is_generated),
        ("limits", shared::check_limits_are_generated),
        ("messages", shared::check_messages_are_generated),
    ];
    for (name, check) in checks {
        if let Err(why) = check(&Swift) {
            panic!("{name}: {why}");
        }
    }
}

/// What only a server does leaves the client as it is.
#[test]
fn server_features_do_not_change_the_client() {
    veld_emit_conformance::check_events_are_ignored_by_clients(&Swift).unwrap();
    veld_emit_conformance::check_events_delivery_is_ignored_by_clients(&Swift).unwrap();
    veld_emit_conformance::check_events_outbox_is_ignored_by_clients(&Swift).unwrap();
}
