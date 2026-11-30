//! Names a generator emits itself, checked against the names of the contract's declarations.
//!
//! A generator names its classes and types after services, endpoints and models with a fixed
//! suffix (`<Endpoint>Request`, `<Service>Service`, `<Service>Hooks`, ...). A model, an enum, a
//! union, an error or an event of the contract that has the same name would be declared twice in
//! one namespace, or shadowed by an import, and the generated code would not compile. Each
//! emitter finds what its output declares (the emitters know their own names) and calls
//! [`clashes`], which reports `E0801` for every declaration that shares a name with something the
//! generator emitted somewhere else.

use std::collections::{BTreeMap, BTreeSet};

use veld_ir::{Decl, DeclKind};

use crate::GenDiagnostic;

/// A declaration of the contract as one target emits it.
#[derive(Debug, Clone)]
pub struct Declared<'a> {
    pub decl: &'a Decl,
    /// The name the target gives it (after the target's escapes).
    pub name: String,
    /// The generated file that declares it.
    pub file: String,
}

/// What the declaration is called in a message: `model`, `error`, `enum`, `union` or `event`.
#[must_use]
pub fn kind_word(d: &Decl) -> &'static str {
    match d.kind {
        DeclKind::Model(_) => "model",
        DeclKind::Error(_) => "error",
        DeclKind::Enum(_) => "enum",
        DeclKind::Union(_) => "union",
        DeclKind::Const(_) => "const",
        DeclKind::Event(_) => "event",
    }
}

/// `E0801` for every declaration whose name is also declared by a file the generator wrote that
/// is not the declaration's own. `emitted` maps a name to the files that declare it; a file that
/// holds a declaration of the contract is never a clash for another one (two declarations of one
/// name in two modules are the compiler's business).
#[must_use]
pub fn clashes(
    target: &str,
    declared: &[Declared<'_>],
    emitted: &BTreeMap<String, BTreeSet<String>>,
) -> Vec<GenDiagnostic> {
    let own: BTreeSet<&str> = declared.iter().map(|d| d.file.as_str()).collect();
    let mut out = Vec::new();
    for d in declared {
        let Some(files) = emitted.get(&d.name) else {
            continue;
        };
        let others: Vec<&str> = files
            .iter()
            .map(String::as_str)
            .filter(|f| !own.contains(f))
            .collect();
        if others.is_empty() {
            continue;
        }
        let mut diag = GenDiagnostic::new(
            "E0801",
            format!(
                "{kind} `{}` has the name of a type the {target} generator emits itself (in {}), so the generated code would not compile; rename the {kind}. The generator names its types after services, endpoints and models plus a suffix such as `Request`, `Service`, `Hooks`, `Handler`, `Client`, `Facts` or `Sagas`",
                d.decl.name,
                others.join(", "),
                kind = kind_word(d.decl),
            ),
        );
        diag.origin = Some(d.decl.origin.clone());
        out.push(diag);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_emitted_is_no_clash() {
        assert!(clashes("java", &[], &BTreeMap::new()).is_empty());
    }
}
