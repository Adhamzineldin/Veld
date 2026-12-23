//! The warnings of the generator (`Generator::warnings`).

use veld_codegen::{GenDiagnostic, GenRequest};
use veld_ir::Origin;

use crate::tree::Tree;

/// `W0904` (`spec/rules.md` section 5.3): `validate = false` turns off the check before sending
/// and with it the rules. Names the first declaration or endpoint with rules.
#[must_use]
pub fn validation_off(req: &GenRequest<'_>, validate: Option<bool>) -> Vec<GenDiagnostic> {
    if validate != Some(false) {
        return Vec::new();
    }
    let known = |s: &veld_ir::ServiceId| s.index() < req.ir.services.len();
    if !req.services.iter().chain(&req.consumes).all(known) {
        return Vec::new();
    }
    let Ok(tree) = Tree::new(req) else {
        return Vec::new();
    };
    let mut ruled: Vec<(String, Origin)> = Vec::new();
    for d in tree.decls.iter().map(|id| req.ir.decl(*id)) {
        if let Some(rule) = d.rules().first() {
            ruled.push((d.qualified.clone(), rule.origin.clone()));
        }
    }
    for svc in tree.services.iter().map(|id| tree.service(*id)) {
        for ep in &svc.endpoints {
            if let Some(origin) = ep.rules.first_origin() {
                ruled.push((format!("{}.{}", svc.name, ep.name), origin.clone()));
            }
        }
    }
    let Some((first, origin)) = ruled.first() else {
        return Vec::new();
    };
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
    warning.origin = Some(origin.clone());
    vec![warning]
}
