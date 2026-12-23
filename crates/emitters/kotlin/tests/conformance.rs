//! The shared generator conformance kit for the Kotlin client, alone and with OkHttp.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;

use veld_codegen::{
    Capabilities, DynGenerator, FileSet, FrameworkInfo, GenDiagnostic, GenRequest, Role,
    check_capabilities,
};
use veld_emit_conformance as kit;
use veld_emit_conformance::{Clash, KINDS};
use veld_emit_kotlin::Kotlin;
use veld_ir::{Feature, Ir};

/// The generator with a fixed framework: the kit asks a client for none. Without OkHttp there is no
/// WebSocket, which the generator refuses by itself, because the gate is not told the framework
/// (`capabilities.rs`); here that is one capability less.
struct Framework(Option<&'static str>);

impl DynGenerator for Framework {
    fn id(&self) -> &'static str {
        Kotlin.id()
    }

    fn roles(&self) -> &'static [Role] {
        Kotlin.roles()
    }

    fn frameworks(&self, role: Role) -> Vec<FrameworkInfo> {
        Kotlin.frameworks(role)
    }

    fn capabilities(&self, _: Role) -> Capabilities {
        let mut all = Kotlin.capabilities(Role::Client);
        if self.0.is_none() {
            all.0.remove(&Feature::StreamingWs);
        }
        all
    }

    fn generate_dyn(
        &self,
        req: &GenRequest<'_>,
        options: &serde_json::Value,
    ) -> Result<FileSet, Vec<GenDiagnostic>> {
        let framework = self.0.map(str::to_string);
        let req = GenRequest {
            framework,
            ..req.clone()
        };
        Kotlin.generate_dyn(&req, options)
    }
}

#[test]
fn passes_the_kit_on_the_standard_library() {
    kit::check_generator(&Framework(None));
}

#[test]
fn passes_the_kit_with_okhttp() {
    kit::check_generator(&Framework(Some("okhttp")));
}

fn request(ir: &Ir, role: Role) -> GenRequest<'_> {
    GenRequest {
        ir,
        role,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: None,
    }
}

/// Every kind of rule passes the gate and generates, from hand-built and from compiled contracts.
#[test]
fn generates_every_kind_of_rule() {
    let caps = Kotlin.capabilities(Role::Client);
    for ir in [
        kit::ir_with_rule(),
        kit::ir_with_endpoint_rules(),
        kit::compiled_endpoint_rules_contract(),
        kit::compiled_state_machine_contract().0,
        kit::compiled_transition_contract().0,
        kit::compiled_policy_contract().0,
        kit::compiled_principal_read_contract().0,
        kit::compiled_unused_policy_contract(),
    ] {
        let req = request(&ir, Role::Client);
        let gate = check_capabilities(&ir, &req, &caps);
        assert!(gate.is_empty(), "{gate:?}");
        Kotlin.generate_dyn(&req, &kit::options()).unwrap();
    }
}

#[test]
fn generates_the_features_a_client_is_asked_for() {
    kit::check_rollout_is_generated(&Kotlin).unwrap();
    kit::check_derived_is_generated(&Kotlin).unwrap();
    kit::check_version_is_generated(&Kotlin).unwrap();
    kit::check_idempotency_is_generated(&Kotlin).unwrap();
    kit::check_sagas_are_generated(&Kotlin).unwrap();
    kit::check_timed_is_generated(&Kotlin).unwrap();
    kit::check_flags_are_generated(&Kotlin).unwrap();
    kit::check_timeouts_are_generated(&Kotlin).unwrap();
    kit::check_slo_is_generated(&Kotlin).unwrap();
    kit::check_tenancy_is_generated(&Kotlin).unwrap();
    kit::check_limits_are_generated(&Kotlin).unwrap();
    kit::check_messages_are_generated(&Kotlin).unwrap();
}

/// What is the server's own changes nothing here: the files are the same with and without it.
#[test]
fn ignores_what_only_a_server_generates() {
    kit::check_events_are_ignored_by_clients(&Kotlin).unwrap();
    kit::check_events_delivery_is_ignored_by_clients(&Kotlin).unwrap();
    kit::check_events_outbox_is_ignored_by_clients(&Kotlin).unwrap();
}

#[test]
fn has_no_server() {
    let ir = kit::ir_with_rule();
    let found = Kotlin
        .generate_dyn(&request(&ir, Role::Server), &kit::options())
        .unwrap_err();
    assert_eq!(found[0].code, "E0803", "{found:?}");
}

/// A declaration called like a request class: the request class takes its service's name in front.
/// One called like the client itself cannot be told apart and is refused.
#[test]
fn refuses_only_the_names_it_cannot_tell_apart() {
    for kind in KINDS {
        for (name, want) in [
            ("HoldRequest", Clash::Generated),
            ("HoldRequests", Clash::Generated),
            ("RoomsClient", Clash::Refused),
            ("RoomsClients", Clash::Generated),
        ] {
            kit::check_name_clash(&Kotlin, Role::Client, (kind, name), want).unwrap();
        }
    }
}

/// The class of a declaration holds a companion, the class of an error also its `Data`.
#[test]
fn refuses_a_name_its_own_class_already_has() {
    for (kind, name, want) in [
        ("model", "Companion", Clash::Refused),
        ("enum", "Companion", Clash::Refused),
        ("union", "Companion", Clash::Refused),
        ("error", "Companion", Clash::Refused),
        ("error", "Data", Clash::Refused),
        ("model", "Data", Clash::Generated),
    ] {
        kit::check_name_clash(&Kotlin, Role::Client, (kind, name), want).unwrap();
    }
}

/// A keyword cannot be escaped everywhere a class name goes, so it is refused too.
#[test]
fn refuses_a_declaration_called_like_a_keyword() {
    for name in ["object", "typealias"] {
        kit::check_name_clash(&Kotlin, Role::Client, ("model", name), Clash::Refused).unwrap();
    }
}

/// Constants are upper case in Kotlin, so two spellings of one name meet.
#[test]
fn refuses_two_constants_with_one_kotlin_name() {
    let ir = common::compile_source(
        "p",
        "const maxSize: int = 1\nconst MAX_SIZE: int = 2\nservice S at \"/s\" {\n  get \"/\" f() -> 204\n}\n",
    );
    let found = Kotlin
        .generate_dyn(&request(&ir, Role::Client), &kit::options())
        .unwrap_err();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, "E0801");
    assert!(
        found[0].message.contains("same Kotlin name"),
        "{}",
        found[0].message
    );
}

/// `Order.kt` and `ORDER.kt` are one file on Windows and macOS, and so are their class files.
#[test]
fn refuses_two_classes_that_differ_only_in_case() {
    let ir = common::compile_source(
        "p",
        "model Order { a: int }\nmodel ORDER { b: int }\nservice S at \"/s\" {\n  post \"/\" f(body: Order) -> ORDER\n}\n",
    );
    let found = Kotlin
        .generate_dyn(&request(&ir, Role::Client), &kit::options())
        .unwrap_err();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].code, "E0801");
    assert!(
        found[0].message.contains("only in case"),
        "{}",
        found[0].message
    );
}
