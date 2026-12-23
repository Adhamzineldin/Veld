//! The `kotlin` generator (role client).
//!
//! Scaffolded by `cargo xtask new-emitter kotlin`. Start with README.md in this crate.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use serde::Deserialize;
use veld_codegen::{
    Capabilities, FileSet, FrameworkInfo, GenDiagnostic, GenRequest, Generator, LanguageInfo,
    Profile, Role,
};

/// Options of the `kotlin` generator (none yet).
// TODO(kotlin): add typed options here; they come from `[server.options]` or `[client.options]` in veld.toml.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {}

/// The `kotlin` generator.
#[derive(Debug, Default, Clone, Copy)]
pub struct Kotlin;

impl Generator for Kotlin {
    type Options = Options;

    fn id(&self) -> &'static str {
        "kotlin"
    }

    fn roles(&self) -> &'static [Role] {
        &[Role::Client]
    }

    fn frameworks(&self, _role: Role) -> Vec<FrameworkInfo> {
        // TODO(kotlin): list the framework adapters as ONE registry slice of `FrameworkAdapter`s
        // (see `crates/emitters/java/src/frameworks`) and return `framework_infos(ADAPTERS)`.
        Vec::new()
    }

    fn language(&self) -> Option<LanguageInfo> {
        // TODO(kotlin): return the language and its supported versions (the first is the default)
        // to let targets pick one with the option `<language> = "<version>"`.
        None
    }

    fn capabilities(&self, _role: Role) -> Capabilities {
        // EMPTY on purpose. While a feature is not declared here, the host reports `E0801` for
        // every contract that uses it, so this generator can never emit wrong code for it.
        // TODO(kotlin): add one `Feature` at a time, only after its output is implemented,
        // snapshot-tested and round-tripped through the language's real toolchain.
        Capabilities::default()
    }

    fn generate(
        &self,
        req: &GenRequest<'_>,
        _opts: &Options,
        _profile: &Profile,
    ) -> Result<FileSet, Vec<GenDiagnostic>> {
        let mut services = req.services.clone();
        services.extend(req.consumes.iter().copied());
        let mut files = FileSet::new();
        // TODO(kotlin): replace this placeholder. It writes one file per declaration and one
        // per service so that the signature and determinism checks already pass.
        for id in req.ir.reachable_decls(&services) {
            let decl = req.ir.decl(id);
            let text = format!(
                "// TODO(kotlin): emit `{}`\n// sig: {}\n",
                decl.name, decl.sig
            );
            add(
                &mut files,
                format!("types/{}.txt", stem(&decl.qualified)),
                text,
            )?;
        }
        for sid in &services {
            let svc = req.ir.service(*sid);
            let mut text = format!("// TODO(kotlin): emit the `{}` service\n", svc.name);
            for ep in &svc.endpoints {
                text.push_str(&format!("// {} {} -> sig: {}\n", ep.name, ep.path, ep.sig));
            }
            add(
                &mut files,
                format!("services/{}_{}.txt", sid.0, stem(&svc.name)),
                text,
            )?;
        }
        Ok(files)
    }
}

/// A file-name-safe form of a qualified name.
fn stem(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn add(files: &mut FileSet, path: String, text: String) -> Result<(), Vec<GenDiagnostic>> {
    files
        .add(path, text)
        .map_err(|e| vec![GenDiagnostic::new("E0899", e.to_string())])
}
