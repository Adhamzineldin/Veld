//! The warnings of the generator (`Generator::warnings`).

use veld_codegen::{GenDiagnostic, GenRequest, warnings};

use crate::tree::Tree;

/// `W0904` (`spec/rules.md` section 5.3): `validate = false` turns off the check before sending
/// and with it the rules.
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
    let warning = warnings::validation_off(req.ir, &tree.decls, &tree.services);
    warning.into_iter().collect()
}
