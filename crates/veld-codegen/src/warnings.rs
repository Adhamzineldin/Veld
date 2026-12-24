//! Warnings that several generators give in the same words (`Generator::warnings`).

use veld_ir::{DeclId, Ir, Origin, ServiceId};

use crate::GenDiagnostic;

/// `W0904` (`spec/rules.md` section 5.3), for a target whose option `validate` is `false`: names
/// the first of the declarations and endpoints with rules, and points at its first rule. `None`
/// when nothing the target generates has a rule.
#[must_use]
pub fn validation_off(ir: &Ir, decls: &[DeclId], services: &[ServiceId]) -> Option<GenDiagnostic> {
    let of_decls = decls.iter().filter_map(|id| {
        let d = ir.decl(*id);
        let rule = d.rules().first()?;
        Some((d.qualified.clone(), &rule.origin))
    });
    let of_endpoints = services.iter().map(|id| ir.service(*id)).flat_map(|svc| {
        svc.endpoints.iter().filter_map(|ep| {
            let origin = ep.rules.first_origin()?;
            Some((format!("{}.{}", svc.name, ep.name), origin))
        })
    });
    let ruled: Vec<(String, &Origin)> = of_decls.chain(of_endpoints).collect();
    let (first, origin) = ruled.first()?;
    let more = match ruled.len() {
        1 => String::new(),
        n => format!(" and {} more", n - 1),
    };
    let mut warning = GenDiagnostic::new(
        "W0904",
        format!(
            "request validation is off (`validate = false`), so the rules of `{first}`{more} are not enforced on requests, WebSocket messages or by the client's local check"
        ),
    );
    warning.origin = Some((*origin).clone());
    Some(warning)
}
