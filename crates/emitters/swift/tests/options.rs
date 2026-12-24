//! Options, refusals and warnings: what a person hears when the generator cannot go on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{compile_text, orders_ir, service_id, swift, text, try_swift};
use serde_json::{Value, json};
use veld_codegen::{DynGenerator, GenDiagnostic, GenRequest, Role};
use veld_emit_swift::Swift;
use veld_ir::Ir;

fn request(ir: &Ir, role: Role) -> GenRequest<'_> {
    GenRequest {
        ir,
        role,
        services: ir.services.iter().map(|s| s.id).collect(),
        consumes: vec![],
        framework: None,
    }
}

/// The only diagnostic of a contract that is refused.
fn refusal(contract: &str) -> GenDiagnostic {
    let ir = compile_text(contract, "shop");
    let mut diags = try_swift(&ir, &Value::Null).expect_err("a refusal");
    assert_eq!(diags.len(), 1, "{diags:?}");
    diags.remove(0)
}

const PING: &str = "service Rooms at \"/rooms\" { get \"/\" ping() -> string }";

#[test]
fn the_module_option_names_the_package_and_its_folder() {
    let ir = orders_ir("orders");
    let files = swift(&ir, &json!({ "module": "ShopKit" }));
    assert!(text(&files, "Package.swift").contains("name: \"ShopKit\""));
    assert!(files.paths().all(|p| {
        p == "Package.swift" || p == "README.md" || p.starts_with("Sources/ShopKit/")
    }));
    let plain = swift(&ir, &Value::Null);
    assert!(text(&plain, "Package.swift").contains("name: \"VeldGenerated\""));
}

#[test]
fn bad_options_are_refused() {
    let ir = compile_text(PING, "shop");
    let bad = [
        json!({ "module": "my-api" }),
        json!({ "module": "String" }),
        json!({ "module": "" }),
        json!({ "modul": "Shop" }),
        json!({ "validate": "yes" }),
    ];
    for options in bad {
        let diags = try_swift(&ir, &options).expect_err("a refusal");
        assert_eq!(diags.len(), 1, "{options}: {diags:?}");
        assert_eq!(diags[0].code, "E0802", "{options}: {diags:?}");
    }
}

#[test]
fn a_wrong_role_framework_or_selection_is_refused() {
    let ir = compile_text(PING, "shop");
    let mut framework = request(&ir, Role::Client);
    framework.framework = Some("alamofire".into());
    let mut nothing = request(&ir, Role::Client);
    nothing.services.clear();
    for req in [request(&ir, Role::Server), framework, nothing] {
        let diags = Swift
            .generate_dyn(&req, &Value::Null)
            .expect_err("a refusal");
        assert_eq!(diags[0].code, "E0803", "{diags:?}");
    }
}

/// Two names that become one in Swift are an error that names both, not code that fails to build.
#[test]
fn names_that_become_one_are_refused() {
    let clash = refusal(&format!(
        "model order {{ a: string }}\nmodel Order {{ b: string }}\n\
         service S at \"/s\" {{ post \"/\" make(body: order) -> Order }}\n{PING}"
    ));
    assert_eq!(clash.code, "E0801");
    for name in ["`order`", "`Order`", "rename"] {
        assert!(clash.message.contains(name), "{}", clash.message);
    }
    assert_eq!(clash.origin.map(|o| o.line), Some(1));
}

/// The members a client adds for `@version` and `@idempotent` share a scope with the parameters.
#[test]
fn a_parameter_called_like_an_added_member_is_refused() {
    let clash = refusal(
        "service Rooms at \"/rooms\" {\n  @idempotent\n  post \"/\" make(@query idempotencyKey: string) -> string\n}",
    );
    assert_eq!(clash.code, "E0801");
    assert!(
        clash.message.contains("`idempotencyKey`"),
        "{}",
        clash.message
    );
}

/// A model called like the client of its service keeps its name in the namespace and gets no short
/// one, which the client has.
#[test]
fn a_model_called_like_a_client_gets_no_alias() {
    let ir = compile_text(
        "model RoomsClient { a: string }\nmodel Hold { b: string }\n\
         service Rooms at \"/rooms\" { post \"/\" hold(body: RoomsClient) -> Hold }",
        "shop",
    );
    let files = swift(&ir, &Value::Null);
    let aliases = text(&files, "Sources/VeldGenerated/Aliases.swift");
    assert!(
        aliases.contains("public typealias Hold = ShopAPI.Hold"),
        "{aliases}"
    );
    assert!(!aliases.contains("RoomsClient"), "{aliases}");
}

/// `W0904`: turning validation off also turns the rules off, once, at the first rule.
#[test]
fn turning_validation_off_warns_about_rules() {
    let ruled = compile_text(
        "model Stay {\n  from: int\n  to: int\n  rule ordered: from < to\n}\n\
         service Rooms at \"/rooms\" { post \"/\" hold(body: Stay) -> string }",
        "shop",
    );
    let warnings =
        |ir: &Ir, options: Value| Swift.warnings_dyn(&request(ir, Role::Client), &options);
    let off = warnings(&ruled, json!({ "validate": false }));
    assert_eq!(off.len(), 1, "{off:?}");
    assert_eq!(off[0].code, "W0904");
    assert!(
        off[0].message.contains("`shop:api.Stay`"),
        "{}",
        off[0].message
    );
    assert_eq!(off[0].origin.as_ref().map(|o| o.line), Some(4));
    assert!(warnings(&ruled, Value::Null).is_empty());
    let plain = compile_text(PING, "shop");
    assert!(warnings(&plain, json!({ "validate": false })).is_empty());
    let guarded = compile_text(
        "model Stay { guests: int }\nservice Rooms at \"/rooms\" {\n  @auth(none)\n  post \"/\" hold(body: Stay) -> string {\n    require body.guests <= 10\n  }\n}",
        "shop",
    );
    let off = warnings(&guarded, json!({ "validate": false }));
    assert_eq!(off.len(), 1, "{off:?}");
    assert!(off[0].message.contains("`Rooms.hold`"), "{off:?}");
}

/// Only what the selected services reach is generated.
#[test]
fn other_services_leave_no_trace() {
    let ir = compile_text(
        &format!(
            "model Secret {{ a: string }}\nservice Vault at \"/v\" {{ get \"/\" open() -> Secret }}\n{PING}"
        ),
        "shop",
    );
    let mut req = request(&ir, Role::Client);
    req.services = vec![service_id(&ir, "Rooms")];
    let files = Swift.generate_dyn(&req, &Value::Null).unwrap();
    for (path, bytes) in files.iter() {
        let content = String::from_utf8_lossy(bytes);
        assert!(
            !content.contains("Vault") && !content.contains("ShopAPI.Secret"),
            "{path}"
        );
    }
}

#[test]
fn the_readme_names_the_module_and_every_client() {
    let files = swift(&orders_ir("orders"), &json!({ "module": "ShopKit" }));
    let readme = text(&files, "README.md");
    assert!(readme.starts_with("# ShopKit\n"), "{readme}");
    assert!(!readme.contains("{module}"), "{readme}");
    for row in [
        "| `Orders` | `OrdersClient` |",
        "| `orders` | `OrdersAPI` |",
    ] {
        assert!(readme.contains(row), "{row}\n{readme}");
    }
    assert!(!readme.contains("{client}"));
}
