//! Hover on the platform syntax: a timed or flagged `flow`, a flag name, and a step of a saga.

use veld_compiler::syntax::ast::DeclKind;

use crate::hover::{one_line, src};
use crate::query::service_ast;
use crate::scope::Local;
use crate::words;
use crate::workspace::Analysis;

/// The `flow` word: what the keyword says, then the edges of the line and what the line adds.
pub(crate) fn flow_hover(a: &Analysis, decl: usize, flow: usize) -> Option<String> {
    let ix = &a.index;
    let d = ix.decls.get(decl)?;
    let DeclKind::Enum(e) = &ix.decl_ast(d)?.kind else {
        return None;
    };
    let fl = e.flows.get(flow)?;
    let mut out = words::word("flow").map(words::describe)?;
    let chain: Vec<&str> = fl.states.iter().map(|s| s.name.as_str()).collect();
    out.push_str(&format!("\n\n`{}`: {}\n", d.name, chain.join(" -> ")));
    if let Some(after) = &fl.after {
        let text = one_line(src(ix, after.span));
        out.push_str(&format!(
            "- waits: a value must have been in the source state for `{text}` before it may move; only a `transition` with `since` takes this edge\n"
        ));
    }
    if let Some(em) = &fl.emits {
        out.push_str(&format!(
            "- emits: `{}` is published when a transition along this edge succeeds\n",
            em.name
        ));
    }
    if let Some(f) = &fl.flag {
        out.push_str(&format!(
            "- flag: the edge exists only while `{}` is on\n",
            f.name
        ));
    }
    Some(out)
}

/// A flag name: what a flag is and how many statements of the workspace it gates.
pub(crate) fn flag_hover(a: &Analysis, name: &str) -> String {
    let n = crate::flags::uses(&a.index).get(name).copied().unwrap_or(0);
    let used = match n {
        0 => "no statement of the workspace uses it".to_owned(),
        1 => "gates 1 statement of the workspace".to_owned(),
        n => format!("gates {n} statements of the workspace"),
    };
    format!(
        "```veld\nflag \"{name}\"\n```\nA statement that ends with `when flag(\"{name}\")` exists only while this flag is on; the application's flag provider answers. In an example, `given flag \"{name}\"` turns it on.\n\n- {used}\n"
    )
}

/// A step of a saga: its call, its compensation and the value it gives to the steps after it.
pub(crate) fn step_hover(a: &Analysis, at: (usize, usize, usize), l: &Local) -> Option<String> {
    let ix = &a.index;
    let sd = service_ast(ix, at.0)?;
    let ep = sd.endpoints.get(at.1)?;
    let saga = ep.saga.as_ref()?;
    let st = saga.steps.get(at.2)?;
    let mut out = format!("```veld\n{}\n```\n", one_line(src(ix, st.span)));
    out.push_str(&format!(
        "- step {} of {} in saga `{}`\n",
        at.2 + 1,
        saga.steps.len(),
        ep.name.name
    ));
    out.push_str(&format!(
        "- value: `{}: {}`, the success value of `{}.{}`; the steps after it read it as `{}`\n",
        st.name.name,
        l.val.show(ix),
        st.call.service.name,
        st.call.endpoint.name,
        st.name.name
    ));
    match &st.compensate {
        Some(c) => out.push_str(&format!(
            "- compensation: `{}`; it runs, in reverse order, when a later step fails\n",
            one_line(src(ix, c.span))
        )),
        None if at.2 + 1 == saga.steps.len() => {
            out.push_str("- compensation: none; the last step has nothing after it to fail\n");
        }
        None => out.push_str(
            "- compensation: none; once it has run, the saga cannot be undone past it (`W1201`)\n",
        ),
    }
    Some(out)
}
