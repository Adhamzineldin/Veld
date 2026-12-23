//! The `swift` generator: a client package for iOS, macOS, Linux and Windows
//! (`spec/targets/mobile.md`, `spec/targets/swift.md`).
//!
//! [`tree`] plans names and forms, [`models`] and [`rules`] write the declarations, [`client`] the
//! services, [`policy`] the offline decisions, [`messages`] the catalogs and [`package`] the files
//! around them. The runtime is a set of Swift files in `runtime/`, embedded by [`runtime`].

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod client;
mod examples;
mod expr;
mod machine;
mod messages;
mod models;
mod names;
mod package;
mod policy;
mod readme;
mod rules;
mod runtime;
mod tree;
mod types;
mod util;
mod warn;

use serde::Deserialize;
use veld_codegen::{
    Capabilities, FileSet, FrameworkInfo, GenDiagnostic, GenRequest, Generator, LanguageInfo,
    Profile, Role, check_capabilities,
};
use veld_ir::Feature;

/// Options of the `swift` generator (`spec/targets/swift.md` section 1).
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    /// The name of the Swift module and package, `VeldGenerated` when it is not set.
    pub module: Option<String>,
    /// Check requests before sending. On when it is not set.
    pub validate: Option<bool>,
}

const DEFAULT_MODULE: &str = "VeldGenerated";

/// What the client supports: the rows of `spec/targets/mobile.md` section 2 that say `yes`.
const FEATURES: [Feature; 27] = [
    Feature::Unions,
    Feature::Constraints,
    Feature::Consts,
    Feature::Page,
    Feature::Bytes,
    Feature::Auth,
    Feature::Headers,
    Feature::Middleware,
    Feature::StreamingSse,
    Feature::StreamingWs,
    Feature::RulesInvariants,
    Feature::RulesDerived,
    Feature::RulesEndpoint,
    Feature::RulesTransitions,
    Feature::RulesTimed,
    Feature::RulesPolicies,
    Feature::RulesFlags,
    Feature::RulesRollout,
    Feature::RulesVersion,
    Feature::Idempotency,
    Feature::Sagas,
    Feature::Timeouts,
    Feature::Limits,
    Feature::Slo,
    Feature::Tenancy,
    Feature::Messages,
    Feature::Events,
];

/// The `swift` generator.
#[derive(Debug, Default, Clone, Copy)]
pub struct Swift;

impl Generator for Swift {
    type Options = Options;

    fn id(&self) -> &'static str {
        "swift"
    }

    fn roles(&self) -> &'static [Role] {
        &[Role::Client]
    }

    fn frameworks(&self, _role: Role) -> Vec<FrameworkInfo> {
        Vec::new()
    }

    fn language(&self) -> Option<LanguageInfo> {
        None
    }

    fn capabilities(&self, _role: Role) -> Capabilities {
        FEATURES
            .into_iter()
            .fold(Capabilities::default(), Capabilities::with)
    }

    fn generate(
        &self,
        req: &GenRequest<'_>,
        opts: &Options,
        _profile: &Profile,
    ) -> Result<FileSet, Vec<GenDiagnostic>> {
        precheck(req, &self.capabilities(req.role))?;
        let module = opts.module.as_deref().unwrap_or(DEFAULT_MODULE);
        if !names::is_module_name(module) {
            return Err(vec![GenDiagnostic::new(
                "E0802",
                format!("option `module`: `{module}` cannot be the name of a Swift module"),
            )]);
        }
        let tree = tree::Tree::new(req)?;
        let dir = format!("Sources/{module}");
        let mut files = FileSet::new();
        util::add_file(&mut files, "Package.swift", package::manifest(module))?;
        runtime::emit(&mut files, &dir)?;
        let policies = policy::Policies::new(&tree);
        util::add_file(&mut files, "README.md", readme::render(&tree, module))?;
        package::emit_namespaces(&mut files, &tree, &policies, &dir)?;
        package::emit_decls(&mut files, &tree, &dir)?;
        let validate = opts.validate.unwrap_or(true);
        client::emit(&mut files, &tree, &policies, validate, &dir)?;
        package::emit_aliases(&mut files, &tree, &dir)?;
        Ok(files)
    }

    fn warnings(&self, req: &GenRequest<'_>, opts: &Options) -> Vec<GenDiagnostic> {
        warn::validation_off(req, opts.validate)
    }
}

/// The checks before anything is written: the role, the services and the capabilities.
fn precheck(req: &GenRequest<'_>, caps: &Capabilities) -> Result<(), Vec<GenDiagnostic>> {
    let refuse = |message: String| Err(vec![GenDiagnostic::new("E0803", message)]);
    if req.role != Role::Client {
        return refuse("the swift generator only produces the `client` role".to_string());
    }
    if let Some(framework) = &req.framework {
        return refuse(format!(
            "unknown framework `{framework}`: the swift generator has none"
        ));
    }
    if req.services.is_empty() {
        return refuse("no services selected for generation".to_string());
    }
    let mut ids = req.services.iter().chain(&req.consumes);
    if let Some(bad) = ids.find(|s| s.index() >= req.ir.services.len()) {
        return refuse(format!("unknown service id {}", bad.0));
    }
    let diags = check_capabilities(req.ir, req, caps);
    if diags.is_empty() { Ok(()) } else { Err(diags) }
}
