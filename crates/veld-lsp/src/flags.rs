//! The flags a workspace uses (`spec/platform.md` section 11): which names appear in a
//! `when flag("name")` suffix and how many statements each one gates. Hover and completion read
//! this list, so a name is offered only when some statement uses it.

use std::collections::BTreeMap;

use veld_compiler::index::Index;
use veld_compiler::syntax::ast::{self, DeclKind};

/// Every flag name written in the workspace, with the number of statements it gates.
#[must_use]
pub fn uses(ix: &Index) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    let mut count = |f: &Option<ast::FlagSuffix>| {
        if let Some(f) = f {
            *out.entry(f.name.clone()).or_insert(0) += 1;
        }
    };
    for file in &ix.files {
        for d in &file.ast.decls {
            match &d.kind {
                DeclKind::Model(m) => m.rules.iter().for_each(|r| count(&r.flag)),
                DeclKind::Error(e) => e.rules.iter().for_each(|r| count(&r.flag)),
                DeclKind::Event(e) => e.rules.iter().for_each(|r| count(&r.flag)),
                DeclKind::Enum(e) => e.flows.iter().for_each(|f| count(&f.flag)),
                DeclKind::Service(s) => {
                    for st in s
                        .endpoints
                        .iter()
                        .filter_map(|e| e.block.as_ref())
                        .flat_map(|b| b.stmts.iter())
                    {
                        match st {
                            ast::Stmt::Require(r) => count(&r.flag),
                            ast::Stmt::Ensure(e) => count(&e.flag),
                            ast::Stmt::Fact(_) | ast::Stmt::Transition(_) | ast::Stmt::Allow(_) => {
                            }
                        }
                    }
                }
                DeclKind::Union(_) | DeclKind::Const(_) | DeclKind::Channel(_) => {}
            }
        }
        for c in file.ast.policies.iter().flat_map(|p| p.clauses.iter()) {
            count(&c.flag);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::build;

    #[test]
    fn counts_the_statements_each_flag_gates() {
        let src = "model M { a: int rule r: a > 0 when flag(\"x\") rule s: a < 9 when flag(\"x\") }\n\
                   enum E { a, b flow a -> b when flag(\"y\") }\n\
                   principal M\n\
                   policy P(m: M) { permit when m.a > 0 when flag(\"z\") }\n";
        let ix = build(&[("p", "m.veld", src)]);
        let u = uses(&ix);
        assert_eq!(u.get("x"), Some(&2));
        assert_eq!(u.get("y"), Some(&1));
        assert_eq!(u.get("z"), Some(&1));
    }
}
