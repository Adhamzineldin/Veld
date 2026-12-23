//! `veld context`: the compact contract for an agent's context window. Prints; writes nothing.

use std::path::Path;

use anyhow::{Context as _, Result};

use crate::cli::ContextArgs;
use crate::error::Exit;
use crate::pipeline;
use crate::ui::Ui;

pub fn run(ui: &Ui, config: Option<&Path>, args: &ContextArgs) -> Result<Exit> {
    let project = pipeline::load_project(config)?;
    let Some(selection) = crate::selection::resolve(ui, &project, &args.select)? else {
        return Ok(Exit::Ok);
    };
    let Some(done) = pipeline::compile_or_report(ui, project)? else {
        return Ok(Exit::User);
    };
    // The whole workspace includes the registry packages it imports; `-p` is exactly the members.
    let wanted = |name: &str| selection.full || selection.has(name);
    let context = veld_tools::context(&done.ir, &wanted);
    if ui.is_json() {
        let value = serde_json::to_value(&context).context("cannot serialize the context")?;
        ui.result(|| value);
    } else {
        ui.raw(&context.text());
    }
    Ok(Exit::Ok)
}
