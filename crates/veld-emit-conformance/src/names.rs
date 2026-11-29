//! Conformance checks for a declaration that is called like a type the generator emits itself
//! (`spec/targets/java.md` and `spec/targets/typescript.md`, "Names that clash").
//!
//! A generator names its types after services, endpoints and models plus a fixed suffix
//! (`<Endpoint>Request`, `<Service>Service`, ...). A model, error, enum or union of the contract
//! with the same name would be declared twice or shadowed in the generated code, which then does
//! not compile. A generator for which this is so refuses the contract with `E0801` (never emits
//! it); a generator whose output keeps the two apart generates it.

use veld_codegen::{DynGenerator, GenRequest, Role};
use veld_ir::{Ir, ServiceId};

use crate::compile;

/// What the generator does with a declaration that has the name of one of its own types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Clash {
    /// Refused with `E0801` at the declaration, naming it.
    Refused,
    /// Generated: the two never share a namespace.
    Generated,
}

/// The kinds of declaration a name can clash through.
pub const KINDS: [&str; 4] = ["model", "error", "enum", "union"];

/// A contract with one service `Rooms` (endpoint `hold`, which returns the declaration) and a
/// declaration of `kind` called
/// `name`, on line 1 so that the origin is easy to check.
///
/// # Panics
/// When `kind` is not one of [`KINDS`].
#[must_use]
pub fn clash_source(kind: &str, name: &str) -> String {
    let declaration = match kind {
        "model" => format!("model {name} {{ a: string }}"),
        "error" => format!("error {name} 409 {{ a: string }}"),
        "enum" => format!("enum {name} {{\n  one\n  two\n}}"),
        "union" => format!("union {name} {{ x: Input, y: Reply }}"),
        other => panic!("no declaration of kind `{other}`"),
    };
    // The endpoint names the declaration, so the files of the service see it: a clash only breaks
    // the generated code where one file sees both names.
    let returns = if kind == "error" {
        format!("Reply | {name}")
    } else {
        name.to_string()
    };
    format!(
        "{declaration}\nmodel Input {{ a: string }}\nmodel Reply {{ b: string }}\n\nservice Rooms at \"/rooms\" {{\n  post \"/hold\" hold(body: Input) -> {returns}\n}}\n"
    )
}

/// Generates the contract of [`clash_source`] for `role` and compares the answer with `want`.
///
/// # Errors
/// A description of what the generator did instead: files where a refusal was due (they would not
/// compile), a refusal where files were due, or a refusal that is not one `E0801` that names the
/// declaration at its line.
pub fn check_name_clash(
    generator: &dyn DynGenerator,
    role: Role,
    (kind, name): (&str, &str),
    want: Clash,
) -> Result<(), String> {
    let ir = compile("name_clash", &clash_source(kind, name));
    let services: Vec<ServiceId> = ir.services.iter().map(|s| s.id).collect();
    let req = GenRequest {
        ir: &ir,
        role,
        services,
        consumes: vec![],
        framework: None,
    };
    let what = format!("{} {kind} `{name}`", role.name());
    match (generator.generate_dyn(&req, &crate::options()), want) {
        (Ok(files), Clash::Generated) if !files.is_empty() => Ok(()),
        (Err(found), Clash::Refused) => refused_at_declaration(&ir, &what, &found, name),
        (other, _) => Err(format!("{what}: wanted {want:?}, got {other:?}")),
    }
}

fn refused_at_declaration(
    ir: &Ir,
    what: &str,
    found: &[veld_codegen::GenDiagnostic],
    name: &str,
) -> Result<(), String> {
    let line = ir
        .decls
        .iter()
        .find(|d| d.name == name)
        .map(|d| d.origin.line);
    let named = format!("`{name}`");
    let good = !found.is_empty()
        && found.iter().all(|d| {
            d.code == "E0801"
                && d.message.contains(&named)
                && d.message.contains("rename")
                && d.origin.as_ref().map(|o| o.line) == line
        });
    if good {
        Ok(())
    } else {
        Err(format!(
            "{what}: wanted one E0801 that names {named} and says to rename it, at line {line:?}, got {found:?}"
        ))
    }
}
